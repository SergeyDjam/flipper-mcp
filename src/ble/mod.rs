pub mod mock;
pub mod pairing;
pub mod transport;

#[cfg(feature = "real-ble")]
pub mod real;

pub use transport::{BleTransport, Characteristic, DeviceInfo};
