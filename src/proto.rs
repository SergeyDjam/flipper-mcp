//! Сгенерированный prost-код из `proto/*.proto`.
//!
//! `build.rs` создаёт `_all.rs` в `OUT_DIR`, который подключает
//! все сгенерированные модули (`pb`, `pb_system`, `pb_storage`, ...).

include!(concat!(env!("OUT_DIR"), "/_all.rs"));
