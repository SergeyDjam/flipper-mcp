use flipper_zero_mcp::ble::{
    mock::MockBleTransport,
    pairing::{find_flipper, pair_with_flipper},
    BleTransport,
};
use serial_test::serial;

#[tokio::test]
#[serial]
async fn scan_finds_flipper() {
    let transport = MockBleTransport::new();
    let devices = transport.scan(1).await.unwrap();
    assert!(!devices.is_empty());
    assert!(devices.iter().any(|d| d.name.contains("Flipper")));
}

#[tokio::test]
#[serial]
async fn pair_with_flipper_success() {
    let transport = MockBleTransport::new();
    let result = pair_with_flipper(&transport, None, 1, "Flipper").await;
    assert!(result.is_ok());
    assert!(transport.is_connected().await);
}

#[tokio::test]
#[serial]
async fn pair_fails_with_wrong_pin() {
    let mut transport = MockBleTransport::new();
    transport.expected_pin = Some("123456".into());
    let result = pair_with_flipper(&transport, Some("000000"), 1, "Flipper").await;
    assert!(result.is_err());
    assert!(matches!(
        result.unwrap_err(),
        flipper_zero_mcp::error::FlipperError::PairingFailed(_)
    ));
}

#[tokio::test]
#[serial]
async fn pair_succeeds_with_correct_pin() {
    let mut transport = MockBleTransport::new();
    transport.expected_pin = Some("123456".into());
    let result = pair_with_flipper(&transport, Some("123456"), 1, "Flipper").await;
    assert!(result.is_ok());
}

#[tokio::test]
#[serial]
async fn connect_failure_propagates() {
    let mut transport = MockBleTransport::new();
    transport.fail_connect = true;
    let result = pair_with_flipper(&transport, None, 1, "Flipper").await;
    assert!(result.is_err());
}

#[tokio::test]
#[serial]
async fn find_flipper_returns_none_for_empty() {
    assert!(find_flipper(&[], "Flipper").is_none());
}

#[tokio::test]
#[serial]
async fn discover_returns_serial_service() {
    let transport = MockBleTransport::new();
    pair_with_flipper(&transport, None, 1, "Flipper")
        .await
        .unwrap();
    let chars = transport.discover().await.unwrap();
    assert!(chars.iter().any(|c| c.properties.write));
    assert!(chars.iter().any(|c| c.properties.notify));
}
