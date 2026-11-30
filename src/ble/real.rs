//! Реализация BLE-транспорта поверх `bluer` + `bluetoothctl`.

#[cfg(feature = "real-ble")]
mod inner {
    use super::super::transport::*;
    use crate::error::{FlipperError, Result};
    use async_trait::async_trait;
    use bluer::{Address, Session};
    use futures::stream::BoxStream;
    use futures::StreamExt;
    use std::process::Stdio;
    use std::str::FromStr;
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::process::{Child, ChildStdin, ChildStdout, Command};
    use tokio::sync::Mutex;
    use uuid::Uuid;

    pub struct RealBleTransport {
        session: Session,
        adapter_name: String,
        device_address: Arc<Mutex<Option<Address>>>,
        /// Все активные notify/indicate-стримы.
        notify_streams: Arc<Mutex<Vec<BoxStream<'static, Vec<u8>>>>>,
        bluetoothctl_child: Arc<Mutex<Option<Child>>>,
        bluetoothctl_stdin: Arc<Mutex<Option<ChildStdin>>>,
    }

    impl RealBleTransport {
        pub async fn new() -> Result<Self> {
            let session = Session::new()
                .await
                .map_err(|e| FlipperError::Ble(format!("BlueZ session init failed: {e}")))?;

            let adapter = session
                .default_adapter()
                .await
                .map_err(|e| FlipperError::Ble(format!("No default adapter: {e}")))?;

            let adapter_name = adapter.name().to_string();
            tracing::info!(adapter = %adapter_name, "BlueZ adapter opened");

            Ok(Self {
                session,
                adapter_name,
                device_address: Arc::new(Mutex::new(None)),
                notify_streams: Arc::new(Mutex::new(Vec::new())),
                bluetoothctl_child: Arc::new(Mutex::new(None)),
                bluetoothctl_stdin: Arc::new(Mutex::new(None)),
            })
        }

        async fn adapter(&self) -> Result<bluer::Adapter> {
            self.session
                .adapter(&self.adapter_name)
                .map_err(|e| FlipperError::Ble(format!("Adapter not found: {e}")))
        }

        async fn device(&self, address: Address) -> Result<bluer::Device> {
            let adapter = self.adapter().await?;
            adapter
                .device(address)
                .map_err(|e| FlipperError::Ble(format!("Device {address} not found: {e}")))
        }

        async fn find_connected_internal(&self, prefix: &str) -> Result<Option<DeviceInfo>> {
            let adapter = self.adapter().await?;
            let addresses = adapter
                .device_addresses()
                .await
                .map_err(|e| FlipperError::Ble(format!("Device list failed: {e}")))?;

            for addr in addresses {
                let device = match adapter.device(addr) {
                    Ok(d) => d,
                    Err(_) => continue,
                };

                if !device.is_connected().await.unwrap_or(false) {
                    continue;
                }

                let name = device.alias().await.unwrap_or_default();
                let matches = name.starts_with(prefix)
                    || name.starts_with("Control")
                    || name.starts_with("Flipper");

                if matches {
                    tracing::info!(name = %name, addr = %addr, "Found connected device");
                    return Ok(Some(DeviceInfo {
                        name,
                        address: addr.to_string(),
                        rssi: None,
                    }));
                }
            }
            Ok(None)
        }
    }

    struct BtCtlSession {
        child: Child,
        stdin: ChildStdin,
        stdout: ChildStdout,
        buffer: String,
        logged_upto: usize,
    }

    impl BtCtlSession {
        async fn spawn() -> Result<Self> {
            let mut child = Command::new("sh")
                .arg("-c")
                .arg("bluetoothctl 2>&1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .kill_on_drop(true)
                .spawn()
                .map_err(|e| {
                    FlipperError::Ble(format!("Failed to spawn bluetoothctl via sh: {e}"))
                })?;

            let stdin = child.stdin.take().unwrap();
            let stdout = child.stdout.take().unwrap();

            Ok(Self {
                child,
                stdin,
                stdout,
                buffer: String::new(),
                logged_upto: 0,
            })
        }

        async fn send(&mut self, cmd: &str) -> Result<()> {
            tracing::debug!(cmd = %cmd, "bluetoothctl send");
            self.stdin
                .write_all(format!("{cmd}\n").as_bytes())
                .await
                .map_err(|e| FlipperError::Ble(format!("bt write failed: {e}")))?;
            self.stdin
                .flush()
                .await
                .map_err(|e| FlipperError::Ble(format!("bt flush failed: {e}")))?;
            Ok(())
        }

        async fn pump(&mut self, timeout_ms: u64) {
            let deadline =
                tokio::time::Instant::now() + tokio::time::Duration::from_millis(timeout_ms);
            let mut buf = [0u8; 256];

            loop {
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    break;
                }

                match tokio::time::timeout(remaining, self.stdout.read(&mut buf)).await {
                    Ok(Ok(0)) => break,
                    Ok(Ok(n)) => {
                        let chunk = String::from_utf8_lossy(&buf[..n]);
                        self.buffer.push_str(&chunk);

                        while let Some(rel_idx) = self.buffer[self.logged_upto..].find('\n') {
                            let end = self.logged_upto + rel_idx;
                            let line = &self.buffer[self.logged_upto..end];
                            let trimmed = line.trim();
                            if !trimmed.is_empty() {
                                tracing::debug!(bt = %trimmed, "bluetoothctl");
                            }
                            self.logged_upto = end + 1;
                        }
                    }
                    Ok(Err(_)) => break,
                    Err(_) => break,
                }
            }
        }

        async fn wait_for_any(&mut self, needles: &[&str], timeout_secs: u64) -> Option<String> {
            let deadline =
                tokio::time::Instant::now() + tokio::time::Duration::from_secs(timeout_secs);

            loop {
                for needle in needles {
                    if self.buffer.contains(needle) {
                        return Some((*needle).to_string());
                    }
                }

                if tokio::time::Instant::now() >= deadline {
                    return None;
                }

                self.pump(500).await;
            }
        }

        fn tail_lines(&self, n: usize) -> Vec<String> {
            self.buffer
                .lines()
                .rev()
                .take(n)
                .map(|s| s.to_string())
                .collect()
        }

        fn clear_buffer(&mut self) {
            self.buffer.clear();
            self.logged_upto = 0;
        }

        async fn shutdown(mut self) {
            let _ = self.send("quit").await;
            tokio::time::sleep(tokio::time::Duration::from_millis(200)).await;
            let _ = self.child.kill().await;
            let _ = self.child.wait().await;
        }
    }

    fn read_pin_from_tty(prompt: &str) -> Result<String> {
        use std::io::{Read, Write};

        let mut tty = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tty")
            .map_err(|e| FlipperError::Config(format!("Cannot open /dev/tty: {e}")))?;

        write!(tty, "{prompt}").ok();
        tty.flush().ok();

        let mut pin = String::new();
        let mut buf = [0u8; 1];
        loop {
            let n = tty
                .read(&mut buf)
                .map_err(|e| FlipperError::Config(format!("Cannot read /dev/tty: {e}")))?;
            if n == 0 {
                break;
            }
            let c = buf[0] as char;
            if c == '\n' || c == '\r' {
                break;
            }
            write!(tty, "{c}").ok();
            pin.push(c);
        }
        writeln!(tty).ok();
        Ok(pin.trim().to_string())
    }

    #[async_trait]
    impl BleTransport for RealBleTransport {
        async fn scan(&self, timeout_secs: u64) -> Result<Vec<DeviceInfo>> {
            use std::collections::HashMap;

            let adapter = self.adapter().await?;

            let mut discovery = adapter
                .discover_devices()
                .await
                .map_err(|e| FlipperError::Ble(format!("Discovery start failed: {e}")))?;

            let deadline =
                tokio::time::Instant::now() + tokio::time::Duration::from_secs(timeout_secs);

            let mut found: HashMap<String, DeviceInfo> = HashMap::new();
            let mut events_received: u64 = 0;

            while tokio::time::Instant::now() < deadline {
                match tokio::time::timeout(
                    tokio::time::Duration::from_millis(500),
                    discovery.next(),
                )
                .await
                {
                    Ok(Some(event)) => {
                        events_received += 1;

                        let addr = match &event {
                            bluer::AdapterEvent::DeviceAdded(a) => *a,
                            bluer::AdapterEvent::DeviceRemoved(_) => continue,
                            _ => continue,
                        };

                        if let Ok(device) = adapter.device(addr) {
                            let name = device.alias().await.unwrap_or_default();
                            let rssi = device.rssi().await.ok().flatten();

                            let key = addr.to_string();
                            found.entry(key).or_insert(DeviceInfo {
                                name,
                                address: addr.to_string(),
                                rssi,
                            });
                        }
                    }
                    Ok(None) => break,
                    Err(_) => continue,
                }
            }

            drop(discovery);
            tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;

            let devices: Vec<DeviceInfo> = found.into_values().collect();

            tracing::info!(
                count = devices.len(),
                events = events_received,
                "Scan complete"
            );

            for d in &devices {
                tracing::debug!(name = %d.name, addr = %d.address, rssi = ?d.rssi, "Scanned");
            }

            Ok(devices)
        }

        async fn connect(&self, address: &str) -> Result<()> {
            let addr = Address::from_str(address)
                .map_err(|e| FlipperError::Ble(format!("Invalid address {address}: {e}")))?;

            let device = self.device(addr).await?;

            if device.is_connected().await.unwrap_or(false) {
                tracing::info!("Device {address} already connected, reusing");
                *self.device_address.lock().await = Some(addr);
                return Ok(());
            }

            tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;

            tracing::info!(addr = %addr, "Pair + connect via bluetoothctl");

            let mut session = BtCtlSession::spawn().await?;

            session.send("agent KeyboardDisplay").await?;
            let _ = session
                .wait_for_any(&["Agent registered", "Failed to register agent"], 10)
                .await;
            tokio::time::sleep(tokio::time::Duration::from_secs(2)).await;

            session.send("default-agent").await?;
            let _ = session
                .wait_for_any(&["Default agent request successful"], 5)
                .await;
            tokio::time::sleep(tokio::time::Duration::from_secs(2)).await;

            session.clear_buffer();
            session.send(&format!("info {address}")).await?;
            let _ = session
                .wait_for_any(&["Paired: yes", "Paired: no", "Device not available"], 10)
                .await;

            let already_paired = session.buffer.contains("Paired: yes");

            if !already_paired {
                tracing::info!("Device not paired, starting pairing");

                session.clear_buffer();
                session.send(&format!("remove {address}")).await?;
                tokio::time::sleep(tokio::time::Duration::from_millis(800)).await;

                session.clear_buffer();
                session.send("scan on").await?;
                tracing::info!("Scanning, waiting for device to appear (up to 180s)...");

                let overall_deadline =
                    tokio::time::Instant::now() + tokio::time::Duration::from_secs(180);

                let mut paired = false;
                let mut last_error: Option<String> = None;

                while tokio::time::Instant::now() < overall_deadline && !paired {
                    session.clear_buffer();
                    session.send(&format!("info {address}")).await?;
                    let _ = session
                        .wait_for_any(&["Device not available", "Paired:", "Name:"], 3)
                        .await;

                    let available =
                        session.buffer.contains("Name:") || session.buffer.contains("Paired:");

                    if !available {
                        tracing::debug!("info: device not visible yet, retrying");
                        tokio::time::sleep(tokio::time::Duration::from_secs(2)).await;
                        continue;
                    }

                    tracing::info!("Device visible, sending pair");
                    session.clear_buffer();
                    session.send(&format!("pair {address}")).await?;

                    let needle = session
                        .wait_for_any(
                            &[
                                "Enter passkey",
                                "Enter PIN code",
                                "Request passkey",
                                "Request PIN code",
                                "Pairing successful",
                                "Failed to pair",
                                "AuthenticationFailed",
                                "AuthenticationCanceled",
                                "not available",
                            ],
                            90,
                        )
                        .await;

                    match needle.as_deref() {
                        Some("Enter passkey")
                        | Some("Enter PIN code")
                        | Some("Request passkey")
                        | Some("Request PIN code") => {
                            tracing::info!("Pairing agent requests PIN");

                            let pin_value =
                                match std::env::var("FLIPPER_PIN").ok().filter(|s| !s.is_empty()) {
                                    Some(p) => p,
                                    None => tokio::task::spawn_blocking(|| {
                                        read_pin_from_tty("Enter PIN shown on Flipper Zero: ")
                                    })
                                    .await
                                    .map_err(|e| {
                                        FlipperError::Ble(format!("tty join failed: {e}"))
                                    })??,
                                };

                            if pin_value.is_empty() {
                                session.shutdown().await;
                                return Err(FlipperError::PairingFailed(
                                    "Empty PIN entered".into(),
                                ));
                            }

                            tracing::info!("Sending PIN to Flipper");
                            session.clear_buffer();
                            session.send(&pin_value).await?;

                            let result = session
                                .wait_for_any(
                                    &[
                                        "Pairing successful",
                                        "Failed to pair",
                                        "AuthenticationFailed",
                                        "AuthenticationCanceled",
                                        "Enter passkey",
                                        "Enter PIN code",
                                    ],
                                    60,
                                )
                                .await;

                            match result.as_deref() {
                                Some("Pairing successful") => {
                                    tracing::info!("Pairing successful");
                                    paired = true;
                                }
                                Some("Enter passkey") | Some("Enter PIN code") => {
                                    tracing::warn!("Pairing asked for PIN again, ignoring");
                                    session.shutdown().await;
                                    return Err(FlipperError::PairingFailed(
                                        "pairing asked for PIN twice".into(),
                                    ));
                                }
                                Some(_) => {
                                    let tail = session.tail_lines(10);
                                    session.shutdown().await;
                                    return Err(FlipperError::PairingFailed(format!(
                                        "PIN rejected. Last: {}",
                                        tail.join(" | ")
                                    )));
                                }
                                None => {
                                    last_error = Some("pair timeout after PIN".into());
                                    tracing::warn!("Pair timeout after PIN, retrying");
                                    tokio::time::sleep(tokio::time::Duration::from_secs(2)).await;
                                }
                            }
                        }
                        Some("Pairing successful") => {
                            tracing::info!("Pairing successful (Just Works)");
                            paired = true;
                        }
                        Some("not available") => {
                            tracing::warn!("Device disappeared during pair, retrying");
                            last_error = Some("device disappeared during pair".into());
                            tokio::time::sleep(tokio::time::Duration::from_secs(2)).await;
                        }
                        Some("Failed to pair")
                        | Some("AuthenticationFailed")
                        | Some("AuthenticationCanceled") => {
                            let tail = session.tail_lines(10);
                            session.shutdown().await;
                            return Err(FlipperError::PairingFailed(format!(
                                "pair failed: {}",
                                tail.join(" | ")
                            )));
                        }
                        Some(_) => {
                            let tail = session.tail_lines(10);
                            session.shutdown().await;
                            return Err(FlipperError::PairingFailed(format!(
                                "pair unexpected result. Last: {}",
                                tail.join(" | ")
                            )));
                        }
                        None => {
                            last_error = Some("pair timeout".into());
                            tracing::warn!("Pair timeout, retrying");
                            tokio::time::sleep(tokio::time::Duration::from_secs(2)).await;
                        }
                    }
                }

                if !paired {
                    session.shutdown().await;
                    return Err(FlipperError::PairingFailed(format!(
                        "pair failed after 180s. Last error: {}",
                        last_error.unwrap_or_else(|| "unknown".into())
                    )));
                }

                session.send("scan off").await.ok();
                tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;
            } else {
                tracing::info!("Device already paired, skipping pair step");
            }

            session.clear_buffer();
            session.send(&format!("trust {address}")).await?;
            let _ = session
                .wait_for_any(
                    &["trust succeeded", "already trusted", "Device not available"],
                    5,
                )
                .await;

            const MAX_CONNECT_ATTEMPTS: u32 = 5;
            let mut connected_ok = false;
            let mut last_error_msg = String::new();

            for attempt in 1..=MAX_CONNECT_ATTEMPTS {
                tracing::info!(attempt, max = MAX_CONNECT_ATTEMPTS, "Connecting");

                session.clear_buffer();
                session.send(&format!("disconnect {address}")).await?;
                tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;

                session.clear_buffer();
                session.send(&format!("connect {address}")).await?;

                let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(40);

                let mut success = false;
                let mut abort = false;
                let mut hard_fail = false;

                while tokio::time::Instant::now() < deadline {
                    if session.buffer.contains("Connection successful") {
                        success = true;
                        break;
                    }
                    if session.buffer.contains("le-connection-abort-by-local")
                        || session.buffer.contains("le-connection-timeout")
                    {
                        abort = true;
                        break;
                    }
                    if session.buffer.contains("Failed to connect")
                        || session.buffer.contains("AuthenticationFailed")
                    {
                        hard_fail = true;
                        break;
                    }
                    session.pump(500).await;
                }

                if success {
                    tracing::info!("bluetoothctl: connection successful");
                    connected_ok = true;
                    break;
                }

                let tail = session.tail_lines(6);
                last_error_msg = tail.join(" | ");

                if hard_fail {
                    tracing::warn!(attempt, error = %last_error_msg, "connect hard fail");
                } else if abort {
                    tracing::warn!(attempt, "connect aborted by local, retrying");
                } else {
                    tracing::warn!(attempt, "connect timeout, retrying");
                }

                tokio::time::sleep(tokio::time::Duration::from_secs(2)).await;
            }

            if !connected_ok {
                session.shutdown().await;
                return Err(FlipperError::Ble(format!(
                    "connect failed after {MAX_CONNECT_ATTEMPTS} attempts. Last: {last_error_msg}"
                )));
            }

            let BtCtlSession {
                child,
                stdin,
                stdout: _stdout,
                buffer: _buffer,
                logged_upto: _logged_upto,
            } = session;

            *self.bluetoothctl_stdin.lock().await = Some(stdin);
            *self.bluetoothctl_child.lock().await = Some(child);

            tokio::time::sleep(tokio::time::Duration::from_secs(2)).await;

            let mut connected = false;
            for attempt in 1..=10 {
                let device = self.device(addr).await?;
                if device.is_connected().await.unwrap_or(false) {
                    connected = true;
                    break;
                }
                tracing::warn!(attempt, "bluer has not seen connection yet, retrying");
                tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;
            }

            if !connected {
                return Err(FlipperError::Ble(format!(
                    "After connect, {address} still reports not connected"
                )));
            }

            *self.device_address.lock().await = Some(addr);
            tracing::info!("Connected to {address}");
            Ok(())
        }

        async fn disconnect(&self) -> Result<()> {
            self.notify_streams.lock().await.clear();

            let addr = self.device_address.lock().await.take();
            if let Some(addr) = addr {
                if let Ok(device) = self.device(addr).await {
                    let _ = device.disconnect().await;
                }
            }

            if let Some(mut stdin) = self.bluetoothctl_stdin.lock().await.take() {
                let _ = stdin.write_all(b"quit\n").await;
                let _ = stdin.flush().await;
            }

            if let Some(mut child) = self.bluetoothctl_child.lock().await.take() {
                let _ = child.kill().await;
                let _ = child.wait().await;
            }

            Ok(())
        }

        async fn pair(&self, _pin: Option<&str>) -> Result<()> {
            Ok(())
        }

        async fn discover(&self) -> Result<Vec<Characteristic>> {
            let addr = self
                .device_address
                .lock()
                .await
                .ok_or_else(|| FlipperError::Ble("Not connected".into()))?;

            let device = self.device(addr).await?;

            let services = device
                .services()
                .await
                .map_err(|e| FlipperError::Ble(format!("Services discovery failed: {e}")))?;

            let mut result = Vec::new();

            for service in services {
                let service_uuid = service
                    .uuid()
                    .await
                    .map_err(|e| FlipperError::Ble(format!("Service UUID failed: {e}")))?;

                let chars = service
                    .characteristics()
                    .await
                    .map_err(|e| FlipperError::Ble(format!("Characteristics failed: {e}")))?;

                for ch in chars {
                    let uuid = ch
                        .uuid()
                        .await
                        .map_err(|e| FlipperError::Ble(format!("Char UUID failed: {e}")))?;

                    let flags = ch.flags().await.unwrap_or_default();

                    result.push(Characteristic {
                        uuid,
                        service_uuid,
                        properties: CharacteristicProperties {
                            read: flags.read,
                            write: flags.write,
                            write_without_response: flags.write_without_response,
                            notify: flags.notify,
                            indicate: flags.indicate,
                        },
                    });
                }
            }

            Ok(result)
        }

        async fn write(&self, char_uuid: &Uuid, data: &[u8]) -> Result<()> {
            let addr = self
                .device_address
                .lock()
                .await
                .ok_or_else(|| FlipperError::Ble("Not connected".into()))?;

            let device = self.device(addr).await?;
            let services = device
                .services()
                .await
                .map_err(|e| FlipperError::Ble(format!("Services failed: {e}")))?;

            for service in services {
                let chars = service
                    .characteristics()
                    .await
                    .map_err(|e| FlipperError::Ble(format!("Chars failed: {e}")))?;

                for ch in chars {
                    let uuid = ch
                        .uuid()
                        .await
                        .map_err(|e| FlipperError::Ble(format!("Char UUID failed: {e}")))?;

                    if uuid == *char_uuid {
                        ch.write(data)
                            .await
                            .map_err(|e| FlipperError::Ble(format!("Write failed: {e}")))?;
                        return Ok(());
                    }
                }
            }

            Err(FlipperError::Ble(format!(
                "Characteristic {char_uuid} not found"
            )))
        }

        /// Подписываемся на ВСЕ notify/indicate характеристики.
        ///
        /// Flipper Zero доставляет одно и то же RPC-уведомление сразу
        /// на несколько характеристик. Если подписаться только на одну,
        /// ответа можно вообще не получить.
        async fn subscribe(&self, char_uuid: &Uuid) -> Result<()> {
            let addr = self
                .device_address
                .lock()
                .await
                .ok_or_else(|| FlipperError::Ble("Not connected".into()))?;

            let device = self.device(addr).await?;
            let services = device
                .services()
                .await
                .map_err(|e| FlipperError::Ble(format!("Services failed: {e}")))?;

            let mut streams = self.notify_streams.lock().await;

            for service in services {
                let chars = service
                    .characteristics()
                    .await
                    .map_err(|e| FlipperError::Ble(format!("Chars failed: {e}")))?;

                for ch in chars {
                    let uuid = ch
                        .uuid()
                        .await
                        .map_err(|e| FlipperError::Ble(format!("Char UUID failed: {e}")))?;

                    let flags = ch.flags().await.unwrap_or_default();
                    let is_target = uuid == *char_uuid;
                    let is_notify = flags.notify || flags.indicate;

                    if is_target || is_notify {
                        match ch.notify().await {
                            Ok(stream) => {
                                let boxed: BoxStream<'static, Vec<u8>> = stream.boxed();
                                streams.push(boxed);
                                tracing::info!(
                                    uuid = %uuid,
                                    target = is_target,
                                    notify = flags.notify,
                                    indicate = flags.indicate,
                                    "Subscribed to characteristic"
                                );
                            }
                            Err(e) => {
                                tracing::warn!(
                                    uuid = %uuid,
                                    error = %e,
                                    "Subscribe failed"
                                );
                            }
                        }
                    }
                }
            }

            if streams.is_empty() {
                return Err(FlipperError::Ble(
                    "No notify/indicate characteristics found".into(),
                ));
            }

            Ok(())
        }

        /// Читаем пакеты из всех стримов.
        ///
        /// ВАЖНО: держим мьютекс на `notify_streams` всю функцию. Если
        /// отпускать его между итерациями (как я делал в предыдущей версии),
        /// bluer теряет регистрацию уведомлений и receive() всегда
        /// заканчивается Timeout'ом.
        ///
        /// Дедупликация выполняется на уровне RpcClient:
        ///   - send_main / receive_matching — по command_id;
        ///   - storage_list — по (name, size).
        async fn receive(&self, timeout_ms: u64) -> Result<Vec<u8>> {
            let mut streams = self.notify_streams.lock().await;

            if streams.is_empty() {
                return Err(FlipperError::Ble(
                    "No active notify streams — call subscribe() first".into(),
                ));
            }

            let deadline =
                tokio::time::Instant::now() + tokio::time::Duration::from_millis(timeout_ms);

            loop {
                for stream in streams.iter_mut() {
                    match tokio::time::timeout(
                        tokio::time::Duration::from_millis(50),
                        stream.next(),
                    )
                    .await
                    {
                        Ok(Some(data)) => {
                            tracing::debug!(bytes = data.len(), "Notify received");
                            return Ok(data);
                        }
                        Ok(None) => continue,
                        Err(_) => continue,
                    }
                }

                if tokio::time::Instant::now() >= deadline {
                    return Err(FlipperError::Timeout(0));
                }

                tokio::time::sleep(tokio::time::Duration::from_millis(50)).await;
            }
        }

        async fn is_connected(&self) -> bool {
            let addr = *self.device_address.lock().await;
            if let Some(addr) = addr {
                if let Ok(device) = self.device(addr).await {
                    return device.is_connected().await.unwrap_or(false);
                }
            }
            false
        }

        async fn find_connected(&self, prefix: &str) -> Result<Option<DeviceInfo>> {
            self.find_connected_internal(prefix).await
        }

        async fn find_known(&self, prefix: &str) -> Result<Option<DeviceInfo>> {
            let adapter = self.adapter().await?;
            let addresses = adapter
                .device_addresses()
                .await
                .map_err(|e| FlipperError::Ble(format!("Device list failed: {e}")))?;

            for addr in addresses {
                let device = match adapter.device(addr) {
                    Ok(d) => d,
                    Err(_) => continue,
                };

                if device.is_connected().await.unwrap_or(false) {
                    continue;
                }

                if !device.is_paired().await.unwrap_or(false) {
                    continue;
                }

                let name = device.alias().await.unwrap_or_default();
                let matches = name.starts_with(prefix)
                    || name.starts_with("Control")
                    || name.starts_with("Flipper");

                if matches {
                    tracing::info!(
                        name = %name,
                        addr = %addr,
                        "Found known (bonded) device"
                    );
                    return Ok(Some(DeviceInfo {
                        name,
                        address: addr.to_string(),
                        rssi: None,
                    }));
                }
            }
            Ok(None)
        }
    }
}

#[cfg(feature = "real-ble")]
pub use inner::RealBleTransport;
