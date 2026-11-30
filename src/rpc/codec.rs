use crate::error::{FlipperError, Result};
use prost::Message;

pub fn encode_with_varint<M: Message>(msg: &M) -> Result<Vec<u8>> {
    let payload = msg.encode_to_vec();
    let mut buf = Vec::with_capacity(payload.len() + 5);
    write_varint(payload.len() as u64, &mut buf);
    buf.extend_from_slice(&payload);
    Ok(buf)
}

pub fn decode_with_varint<M: Message + Default>(data: &[u8]) -> Result<(M, usize)> {
    let (len, offset) = read_varint(data)?;
    let end = offset + len as usize;
    if end > data.len() {
        return Err(FlipperError::Decoding(format!(
            "Declared length {len} exceeds buffer {}",
            data.len() - offset
        )));
    }
    let msg = M::decode(&data[offset..end]).map_err(|e| FlipperError::Decoding(e.to_string()))?;
    Ok((msg, end))
}

pub fn write_varint(mut value: u64, buf: &mut Vec<u8>) {
    loop {
        let mut byte = (value & 0x7F) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        buf.push(byte);
        if value == 0 {
            break;
        }
    }
}

pub fn read_varint(data: &[u8]) -> Result<(u64, usize)> {
    let mut result: u64 = 0;
    let mut shift = 0;
    for (i, &byte) in data.iter().enumerate() {
        if i >= 10 {
            return Err(FlipperError::Decoding("Varint too long".into()));
        }
        result |= ((byte & 0x7F) as u64) << shift;
        if byte & 0x80 == 0 {
            return Ok((result, i + 1));
        }
        shift += 7;
    }
    Err(FlipperError::Decoding("Incomplete varint".into()))
}
