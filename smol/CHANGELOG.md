# Changelog
All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.7.1] - 2026-12-10

### Added

- TCP keepalive for server connections: `trillium_smol::config().with_tcp_keepalive(TcpKeepalive::default())`
  has the operating system close connections whose peer has stopped responding. Off by default.
  `TcpKeepalive` is exported from `trillium`.
- `SmolTransport<TcpStream>` implements `Transport::set_tcp_keepalive`.

## [0.7.0] - 2026-06-24

### Added

- `UnixClientConfig`, a `Connector` that dials a fixed Unix domain socket path (Unix only). Each connection opens a fresh `UnixStream`, so a single instance is safe to share across a pooled client making concurrent requests.

### Changed

- **Breaking:** the `Connector` impl on `SmolTransport<async_net::unix::UnixStream>` (an already-connected socket that cloned its shared fd per connection) is removed in favor of `UnixClientConfig`. The previous impl was unsafe for pooled or concurrent use because clones shared one underlying connection.

## [0.6.3] - 2026-06-16

### Added
- The connector now implements `Connector::connect_to` (new in `trillium-server-common`): given a `Destination` carrying pre-resolved socket addresses, it dials those directly instead of resolving the host.
- `reuseport` feature (Unix only, excluding Apple platforms) implementing `FanOut` for `SmolRuntime` and forwarding to `trillium-server-common`'s `reuseport` feature, which enables `config().listeners().bind_reuseport_tcp(addr)` / `.bind_reuseport_tls(addr, acceptor)` / `.with_reuseport_workers(n)`. These bind one `SO_REUSEPORT` listener per worker thread for kernel connection fan-out and run each accept loop on its own single-threaded executor pinned to that core, while the shared multi-threaded global executor continues to host HTTP/3, signals, and application spawns. Worker count defaults to the `WORKERS` environment variable, falling back to the available parallelism. Gated off on Apple platforms, where `SO_REUSEPORT` delivers every connection to a single listener rather than fanning out, so a thread-per-core listener group would offer no benefit.

## [0.6.2] - 2026-05-31

### Added
- Re-export `ListenerConfig` and `IntoListenAddr` from `trillium-server-common`, for multi-listener and advanced binding via `config().listeners()`.

## [0.6.1] - 2026-05-05

### Fixed
- Bump `trillium-server-common` dependency specifier to `0.7` to match the 1.1 release; `0.6.0` was published with a stale `0.6` spec.

## [0.6.0] - 2026-05-05 [YANKED]

### Added
- HTTP/2 support — when the TLS acceptor negotiates `h2` via ALPN, connections are dispatched to the h2 driver instead of HTTP/1.1. Inherited from `trillium-server-common` 0.7; no code changes required to opt in.

## [0.5.0] - 2026-05-02

### Changed
- Compatible with trillium 1.0
- Trillium 1.0 uses [Swansong](https://docs.rs/swansong) instead of Stopper; `config().with_stopper(stopper)` becomes `config().with_swansong(swansong)`
- Free functions `spawn` and `block_on` removed; use `SmolRuntime::default().spawn(fut)` and `SmolRuntime::default().block_on(fut)` respectively
- `ClientConfig::spawn(fut)` → `ClientConfig::runtime().spawn(fut)`

### Added
- `SmolRuntime` implementing `RuntimeTrait`, with methods `spawn`, `block_on`, `delay`, `interval`, and `timeout`
- Unix domain socket client support: `SmolTransport::<UnixStream>::connect_unix(path)`
- `SmolUdpSocket` — UDP transport type implementing `UdpTransport`, used by [`trillium-quinn`](https://docs.rs/trillium-quinn) for HTTP/3
- `Config::spawn(handler)` now returns a `ServerHandle` that is `Clone` and covers the full server lifecycle: `await` it to wait for shutdown, call `handle.info().await` to wait for the server to finish binding and get a `BoundInfo` (bound address, URL, shared state), and `handle.shut_down()` to initiate graceful shutdown
- HTTP/3 support: `config().with_quic(trillium_quinn::QuicConfig::from_single_cert(&cert_pem, &key_pem))` — see the [trillium changelog](https://docs.rs/trillium) for details

### Added
- *(smol)* use async_signal instead of signal_hook_async_std

### Other
- release

## [0.4.1](https://github.com/trillium-rs/trillium/compare/trillium-smol-v0.4.0...trillium-smol-v0.4.1) - 2024-04-12

### Added
- *(smol)* enable the async-io feature on async-global-executor

### Other
- release
- release

## [0.4.0](https://github.com/trillium-rs/trillium/compare/trillium-smol-v0.3.3...trillium-smol-v0.4.0) - 2024-04-04

### Added
- *(smol)* [**breaking**] use trillium-server-common 0.5

### Other
- release
- release
- release
- clippy
- *(deps)* update env_logger requirement from 0.10.1 to 0.11.0

## [0.3.3](https://github.com/trillium-rs/trillium/compare/trillium-smol-v0.3.2...trillium-smol-v0.3.3) - 2024-01-02

### Other
- updated the following local packages: trillium-http, trillium-server-common

## [0.3.2](https://github.com/trillium-rs/trillium/compare/trillium-smol-v0.3.1...trillium-smol-v0.3.2) - 2024-01-02

### Other
- client runtime adapters: perform async dns lookups
- use trillium-http@v0.3.8
- use trillium-http@v0.3.7
- deps
- bump trillium-http
- upgrade deps
- Update async-net requirement from 1.7.0 to 2.0.0
- remove dependency carats
- Update futures-lite requirement from 1.13.0 to 2.0.0
- continue to struggle with port collisions in ci
- Update async-io requirement from 1.13.0 to 2.0.0
