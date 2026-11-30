use super::transport::{BleTransport, DeviceInfo};
use crate::error::{FlipperError, Result};

pub const DEFAULT_DEVICE_PREFIX: &str = "Flipper";

pub fn find_flipper<'a>(devices: &'a [DeviceInfo], prefix: &str) -> Option<&'a DeviceInfo> {
    let alternative = match prefix {
        "Flipper" => Some("Control"),
        "Control" => Some("Flipper"),
        _ => None,
    };

    devices.iter().find(|d| {
        d.name.starts_with(prefix) || alternative.is_some_and(|alt| d.name.starts_with(alt))
    })
}

/// Подключение к Flipper Zero. Возвращает MAC-адрес подключённого
/// устройства — он нужен RpcClient для автоматического переподключения.
pub async fn pair_with_flipper(
    transport: &dyn BleTransport,
    pin: Option<&str>,
    scan_timeout_secs: u64,
    device_prefix: &str,
) -> Result<String> {
    // 1. Уже подключён?
    tracing::info!("Checking for existing connections...");
    if let Some(connected) = transport.find_connected(device_prefix).await? {
        tracing::info!(
            name = %connected.name,
            addr = %connected.address,
            "Active connection found — reusing"
        );
        finish_connect(transport, &connected.address, pin).await?;
        return Ok(connected.address);
    }

    // 2. Известное bonded-устройство?
    tracing::info!("Checking for known (bonded) devices...");
    if let Some(known) = transport.find_known(device_prefix).await? {
        tracing::info!(
            name = %known.name,
            addr = %known.address,
            "Bonded device found — connecting without scan"
        );

        match transport.connect(&known.address).await {
            Ok(()) if transport.is_connected().await => {
                finish_connect(transport, &known.address, pin).await?;
                return Ok(known.address);
            }
            Ok(()) => {
                tracing::warn!(
                    "connect() to bonded device returned Ok, but is_connected() = false; \
                     falling back to scan"
                );
            }
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    "Direct connect to bonded device failed; falling back to scan"
                );
            }
        }
    } else {
        tracing::info!("No bonded device found");
    }

    // 3. Полный скан
    tracing::info!(scan_timeout_secs, "Scanning for device...");
    let devices = transport.scan(scan_timeout_secs).await?;

    tracing::info!(count = devices.len(), "Scan returned devices");
    for d in &devices {
        tracing::debug!(name = %d.name, addr = %d.address, rssi = ?d.rssi, "Device");
    }

    let flipper = find_flipper(&devices, device_prefix)
        .ok_or_else(|| {
            let names: Vec<&str> = devices.iter().map(|d| d.name.as_str()).collect();
            tracing::warn!(available = ?names, "No matching device found");
            FlipperError::DeviceNotFound(device_prefix.into())
        })?
        .clone();

    tracing::info!(name = %flipper.name, addr = %flipper.address, "Found device");
    finish_connect(transport, &flipper.address, pin).await?;
    Ok(flipper.address)
}

async fn finish_connect(
    transport: &dyn BleTransport,
    address: &str,
    pin: Option<&str>,
) -> Result<()> {
    tracing::info!(addr = %address, "Connecting");
    transport.connect(address).await?;

    if !transport.is_connected().await {
        return Err(FlipperError::Ble(format!(
            "After connect(), {address} still reports not connected"
        )));
    }

    tracing::info!("Pairing...");
    transport.pair(pin).await?;

    tracing::info!("Discovering GATT services...");
    let chars = transport.discover().await?;
    tracing::info!(count = chars.len(), "Discovered characteristics");

    for c in &chars {
        tracing::debug!(
            uuid = %c.uuid,
            service = %c.service_uuid,
            write = c.properties.write,
            write_wo = c.properties.write_without_response,
            notify = c.properties.notify,
            indicate = c.properties.indicate,
            "GATT characteristic"
        );
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(name: &str) -> DeviceInfo {
        DeviceInfo {
            name: name.into(),
            address: "AA:BB:CC:DD:EE:FF".into(),
            rssi: Some(-45),
        }
    }

    #[test]
    fn finds_flipper_prefix() {
        let devices = [dev("Flipper Tumbe3d"), dev("iPhone")];
        assert!(find_flipper(&devices, "Flipper").is_some());
    }

    #[test]
    fn finds_control_when_configured_flipper() {
        let devices = [dev("Control Flipper")];
        assert!(find_flipper(&devices, "Flipper").is_some());
    }

    #[test]
    fn returns_none_for_empty() {
        assert!(find_flipper(&[], "Flipper").is_none());
    }
}
