use crate::error::{FlipperError, Result};

pub const DEFAULT_CHUNK_SIZE: usize = 350;

pub fn chunk_data(data: &[u8], chunk_size: usize) -> Result<Vec<Vec<u8>>> {
    if chunk_size == 0 {
        return Err(FlipperError::Chunking("Chunk size cannot be zero".into()));
    }
    if chunk_size > 512 {
        return Err(FlipperError::Chunking(
            "Chunk size exceeds BLE MTU limit".into(),
        ));
    }
    Ok(data.chunks(chunk_size).map(|c| c.to_vec()).collect())
}

pub fn reassemble_chunks(chunks: &[Vec<u8>]) -> Vec<u8> {
    let total: usize = chunks.iter().map(|c| c.len()).sum();
    let mut out = Vec::with_capacity(total);
    for c in chunks {
        out.extend_from_slice(c);
    }
    out
}
