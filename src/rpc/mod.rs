pub mod chunker;
pub mod codec;
pub mod mock;
pub mod session;

use prost::Message;

#[derive(Clone, PartialEq, Message)]
pub struct Empty {}

pub use chunker::{chunk_data, reassemble_chunks, DEFAULT_CHUNK_SIZE};
pub use codec::{decode_with_varint, encode_with_varint, read_varint, write_varint};
pub use mock::MockFlipper;
pub use session::RpcSession;
