use super::codec::{decode_with_varint, encode_with_varint};
use crate::error::Result;
use prost::Message;

pub struct MockFlipper {
    responses: Vec<Vec<u8>>,
    received: Vec<Vec<u8>>,
}

impl MockFlipper {
    pub fn new() -> Self {
        Self {
            responses: Vec::new(),
            received: Vec::new(),
        }
    }

    pub fn enqueue_response<M: Message>(&mut self, msg: &M) -> Result<()> {
        let encoded = encode_with_varint(msg)?;
        self.responses.push(encoded);
        Ok(())
    }

    pub fn handle<M: Message + Default>(&mut self, request: &[u8]) -> Result<Option<Vec<u8>>> {
        let (_msg, _) = decode_with_varint::<M>(request)?;
        self.received.push(request.to_vec());
        if self.responses.is_empty() {
            Ok(None)
        } else {
            Ok(Some(self.responses.remove(0)))
        }
    }

    pub fn received_requests(&self) -> &[Vec<u8>] {
        &self.received
    }

    pub fn pending_responses(&self) -> usize {
        self.responses.len()
    }
}

impl Default for MockFlipper {
    fn default() -> Self {
        Self::new()
    }
}
