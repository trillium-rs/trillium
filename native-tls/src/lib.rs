#![forbid(unsafe_code)]
#![deny(
    clippy::dbg_macro,
    missing_copy_implementations,
    rustdoc::missing_crate_level_docs,
    missing_debug_implementations,
    missing_docs,
    nonstandard_style,
    unused_qualifications
)]
#![allow(
    deprecated,
    reason = "the deprecated items are this crate's own entry points"
)]

//! This crate provides native tls trait implementations for trillium
//! client ([`NativeTlsConfig`]) and server ([`NativeTlsAcceptor`]).
//!
//! ⚠️ This crate is deprecated. On macOS, the platform TLS it wraps stops at TLS 1.2 and has no
//! post-quantum key exchange, and on every platform it does not negotiate HTTP/2. Use
//! [`trillium-rustls`](https://docs.rs/trillium-rustls) or
//! [`trillium-openssl`](https://docs.rs/trillium-openssl).

#[cfg(test)]
#[doc = include_str!("../README.md")]
mod readme {}

pub use async_native_tls;
pub use native_tls::{self, Identity};

mod server;
pub use server::{NativeTlsAcceptor, NativeTlsServerTransport};

mod client;
pub use client::{NativeTlsClientTransport, NativeTlsConfig};
