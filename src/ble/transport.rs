use crate::error::Result;
use async_trait::async_trait;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct DeviceInfo {
    pub name: String,
    pub address: String,
    pub rssi: Option<i16>,
}

#[derive(Debug, Clone)]
pub struct Characteristic {
    pub uuid: Uuid,
    pub service_uuid: Uuid,
    pub properties: CharacteristicProperties,
}

#[derive(Debug, Clone, Default)]
pub struct CharacteristicProperties {
    pub read: bool,
    pub write: bool,
    pub write_without_response: bool,
    pub notify: bool,
    pub indicate: bool,
}

#[async_trait]
pub trait BleTransport: Send + Sync {
    async fn scan(&self, timeout_secs: u64) -> Result<Vec<DeviceInfo>>;
    async fn connect(&self, address: &str) -> Result<()>;
    async fn disconnect(&self) -> Result<()>;
    async fn pair(&self, pin: Option<&str>) -> Result<()>;
    async fn discover(&self) -> Result<Vec<Characteristic>>;
    async fn write(&self, char_uuid: &Uuid, data: &[u8]) -> Result<()>;
    async fn subscribe(&self, char_uuid: &Uuid) -> Result<()>;
    async fn receive(&self, timeout_ms: u64) -> Result<Vec<u8>>;
    async fn is_connected(&self) -> bool;

    /// Найти уже подключённое устройство по префиксу имени.
    async fn find_connected(&self, prefix: &str) -> Result<Option<DeviceInfo>>;

    /// Найти известное (bonded/paired) устройство по префиксу имени,
    /// которое сейчас НЕ подключено. BlueZ помнит bonded-устройства
    /// бессрочно — к ним можно подключаться без сканирования.
    async fn find_known(&self, prefix: &str) -> Result<Option<DeviceInfo>>;
}
