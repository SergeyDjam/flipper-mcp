// End-to-end тест с моками: BLE → RPC → MCP
use flipper_zero_mcp::ble::{mock::MockBleTransport, pairing::pair_with_flipper, BleTransport};
use flipper_zero_mcp::rpc::{encode_with_varint, Empty, MockFlipper, RpcSession};

#[tokio::test]
async fn e2e_pair_and_rpc() {
    // 1. BLE: сканирование и сопряжение
    let transport = MockBleTransport::new();
    pair_with_flipper(&transport, None, 1, "Flipper")
        .await
        .unwrap();
    assert!(transport.is_connected().await);

    // 2. RPC: подготовка сессии
    let session = RpcSession::new();
    let cmd_id = session.next_command_id();
    assert_eq!(cmd_id, 1);

    // 3. RPC: кодирование запроса
    let request = encode_with_varint(&Empty {}).unwrap();

    // 4. Мок Flipper: обработка запроса
    let mut mock = MockFlipper::new();
    mock.enqueue_response(&Empty {}).unwrap();
    let reply = mock.handle::<Empty>(&request).unwrap();
    assert!(reply.is_some());

    // 5. Проверка, что запрос был получен
    assert_eq!(mock.received_requests().len(), 1);
}

#[tokio::test]
async fn e2e_full_flow_with_chunking() {
    let transport = MockBleTransport::new();
    pair_with_flipper(&transport, None, 1, "Flipper")
        .await
        .unwrap();

    // Эмуляция записи большого RPC-сообщения через BLE
    let big_data = vec![0x42u8; 800];
    let chunks =
        flipper_zero_mcp::rpc::chunk_data(&big_data, flipper_zero_mcp::rpc::DEFAULT_CHUNK_SIZE)
            .unwrap();

    let rx_char = uuid::Uuid::parse_str("19ed82ae-ed21-4c9d-4145-000000000000").unwrap();
    for chunk in &chunks {
        transport.write(&rx_char, chunk).await.unwrap();
    }

    let written = transport.take_written().await;
    assert_eq!(written, big_data);
}
