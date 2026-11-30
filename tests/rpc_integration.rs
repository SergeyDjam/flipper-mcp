use flipper_zero_mcp::rpc::{
    chunk_data, decode_with_varint, encode_with_varint, read_varint, reassemble_chunks,
    write_varint, Empty, MockFlipper, RpcSession, DEFAULT_CHUNK_SIZE,
};

#[test]
fn full_encode_decode_cycle() {
    let original = Empty {};
    let encoded = encode_with_varint(&original).unwrap();
    let (decoded, consumed): (Empty, usize) = decode_with_varint(&encoded).unwrap();
    assert_eq!(consumed, encoded.len());
    let _ = decoded;
}

#[test]
fn chunking_large_message() {
    let data = vec![0xABu8; 1000];
    let chunks = chunk_data(&data, DEFAULT_CHUNK_SIZE).unwrap();
    assert!(chunks.len() > 1);
    let reassembled = reassemble_chunks(&chunks);
    assert_eq!(data, reassembled);
}

#[test]
fn session_ids_are_monotonic() {
    let session = RpcSession::new();
    let ids: Vec<u32> = (0..10).map(|_| session.next_command_id()).collect();
    for pair in ids.windows(2) {
        assert!(pair[1] > pair[0]);
    }
}

#[test]
fn mock_flipper_returns_queued_response() {
    let mut mock = MockFlipper::new();
    mock.enqueue_response(&Empty {}).unwrap();

    let request = encode_with_varint(&Empty {}).unwrap();
    let reply = mock.handle::<Empty>(&request).unwrap();
    assert!(reply.is_some());
    assert_eq!(mock.received_requests().len(), 1);
}

#[test]
fn varint_large_value() {
    let mut buf = Vec::new();
    write_varint(1_000_000, &mut buf);
    let (val, _) = read_varint(&buf).unwrap();
    assert_eq!(val, 1_000_000);
}
