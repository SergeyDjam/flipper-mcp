use super::transport::*;
use crate::error::{FlipperError, Result};
use async_trait::async_trait;
use std::sync::Arc;
use tokio::sync::Mutex;
use uuid::Uuid;

pub struct MockBleTransport {
    devices: Vec<DeviceInfo>,
    connected: Arc<Mutex<bool>>,
    paired: Arc<Mutex<bool>>,
    characteristics: Vec<Characteristic>,
    write_buffer: Arc<Mutex<Vec<u8>>>,
    notification_queue: Arc<Mutex<Vec<Vec<u8>>>>,
    pub fail_pairing: bool,
    pub fail_connect: bool,
    pub expected_pin: Option<String>,
}

impl MockBleTransport {
    pub fn new() -> Self {
        let serial_service = Uuid::parse_str("8fe5b3d5-2e7f-4a98-2a48-7acc60fe0000").unwrap();
        let rx_char = Uuid::parse_str("19ed82ae-ed21-4c9d-4145-000000000000").unwrap();
        let tx_char = Uuid::parse_str("19ed82ae-ed21-4c9d-4145-000000000001").unwrap();

        Self {
            devices: vec![DeviceInfo {
                name: "Flipper Tumbe3d".into(),
                address: "80:E1:26:1B:AF:51".into(),
                rssi: Some(-45),
            }],
            connected: Arc::new(Mutex::new(false)),
            paired: Arc::new(Mutex::new(false)),
            characteristics: vec![
                Characteristic {
                    uuid: rx_char,
                    service_uuid: serial_service,
                    properties: CharacteristicProperties {
                        write: true,
                        write_without_response: true,
                        ..Default::default()
                    },
                },
                Characteristic {
                    uuid: tx_char,
                    service_uuid: serial_service,
                    properties: CharacteristicProperties {
                        notify: true,
                        ..Default::default()
                    },
                },
            ],
            write_buffer: Arc::new(Mutex::new(Vec::new())),
            notification_queue: Arc::new(Mutex::new(Vec::new())),
            fail_pairing: false,
            fail_connect: false,
            expected_pin: None,
        }
    }

    pub async fn push_notification(&self, data: Vec<u8>) {
        self.notification_queue.lock().await.push(data);
    }

    pub async fn take_written(&self) -> Vec<u8> {
        let mut buf = self.write_buffer.lock().await;
        std::mem::take(&mut *buf)
    }
}

impl Default for MockBleTransport {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl BleTransport for MockBleTransport {
    async fn scan(&self, _timeout_secs: u64) -> Result<Vec<DeviceInfo>> {
        Ok(self.devices.clone())
    }

    async fn connect(&self, _address: &str) -> Result<()> {
        if self.fail_connect {
            return Err(FlipperError::Ble("Connection refused".into()));
        }
        *self.connected.lock().await = true;
        Ok(())
    }

    async fn disconnect(&self) -> Result<()> {
        *self.connected.lock().await = false;
        Ok(())
    }

    async fn pair(&self, pin: Option<&str>) -> Result<()> {
        if self.fail_pairing {
            return Err(FlipperError::PairingFailed("Pairing rejected".into()));
        }
        if let Some(expected) = &self.expected_pin {
            match pin {
                Some(p) if p == expected => {}
                _ => return Err(FlipperError::PairingFailed("Invalid PIN".into())),
            }
        }
        *self.paired.lock().await = true;
        Ok(())
    }

    async fn discover(&self) -> Result<Vec<Characteristic>> {
        Ok(self.characteristics.clone())
    }

    async fn write(&self, _char_uuid: &Uuid, data: &[u8]) -> Result<()> {
        self.write_buffer.lock().await.extend_from_slice(data);
        Ok(())
    }

    async fn subscribe(&self, _char_uuid: &Uuid) -> Result<()> {
        Ok(())
    }

    async fn receive(&self, timeout_ms: u64) -> Result<Vec<u8>> {
        let start = std::time::Instant::now();
        loop {
            {
                let mut q = self.notification_queue.lock().await;
                if !q.is_empty() {
                    return Ok(q.remove(0));
                }
            }
            if start.elapsed().as_millis() > timeout_ms as u128 {
                return Err(FlipperError::Timeout(0));
            }
            tokio::time::sleep(tokio::time::Duration::from_millis(10)).await;
        }
    }

    async fn is_connected(&self) -> bool {
        *self.connected.lock().await
    }

    async fn find_connected(&self, prefix: &str) -> Result<Option<DeviceInfo>> {
        if *self.connected.lock().await {
            Ok(self
                .devices
                .iter()
                .find(|d| d.name.starts_with(prefix))
                .cloned())
        } else {
            Ok(None)
        }
    }

    async fn find_known(&self, _prefix: &str) -> Result<Option<DeviceInfo>> {
        // В мок-режиме не считаем устройства bonded, чтобы срабатывал
        // fallback на scan() и тесты вели себя предсказуемо.
        Ok(None)
    }
}
