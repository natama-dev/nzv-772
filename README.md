# Nana Imut

Nana Imut is a private watch-together app for exactly two people. Two paired phones watch the same video in sync, with chat and reactions, while every feature is end-to-end encrypted. A small host program runs on a home laptop only during a session and is reached through a private tunnel address. The app is not public: only the two paired devices can pass the host gate, and everyone else receives one identical generic rejection.

## Workspace layout

- `crates/nana-core` — shared protocol types: protocol version, handshake messages, the signed challenge message, and hex helpers.
- `crates/nana-host` — the host backend. An axum server bound to `127.0.0.1:8788` by default that enforces the device gate: a paired-device allowlist in SQLite, single-use Ed25519 challenges, short-lived session tokens, and per-IP rate limiting.
- `crates/nana-client` — the client library used by the phone app later: device keypair handling and the handshake flow.

## Running the tests

```sh
cargo test --workspace
```

## Running the host

```sh
cargo run -p nana-host
```

The host reads `NANA_BIND` (default `127.0.0.1:8788`) and `NANA_DB` (default `nana-host.db`) from the environment. A device public key can be added to the allowlist with:

```sh
cargo run -p nana-host -- pair <device-public-key-hex>
```

## Milestone M0 scope

M0 is the foundation only: the protocol handshake, the device gate, session tokens, rate limiting, and one authenticated endpoint proving the gate end to end. Pairing, accounts, sync, video, and the phone UI arrive in later milestones.
