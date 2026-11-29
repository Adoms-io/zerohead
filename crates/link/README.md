# zerohead-link

`zerohead-link` is the Rust computer-side client for zerohead Connect. It handles device-code sign-in, computer registration and unlinking, the outbound computer relay socket, offline access-pass checks, HPKE sessions with connected devices, and encrypted Web Push payloads.

## API

- `ConnectConfig::new(base_url) -> Result<ConnectConfig, LinkError>` validates the configured `http`/`https` origin and builds a rustls HTTP client with timeouts, bounded response reads, and redirects disabled (`Policy::none()`).
- `start_device_login` returns a `DeviceLogin` with the verification URL and user code. `poll_device_login` does not sleep before the first attempt, then waits the advertised interval counted from when the previous answer arrived (the service counts from when it handled that poll), adds 5 seconds on `slow_down`, and returns `Pending`, `SlowDown`, `Approved(AccountSession)`, `Denied`, or `Expired`.
- `generate_computer_keys`, `register_computer`, and `unlink_computer(cfg, session, link)` manage the computer's long-lived key and Connect registration. `unlink_computer` requires the `AccountSession` because the service's `DELETE /v1/computers/:id` route rejects computer credentials.
- `Link::start` maintains the outbound relay socket and returns a receiver for authenticated `Session`s. Implement `DevicePins` to persist device public keys. `Link::status()` returns `Connecting`, `Online`, `Offline { retry_in }` (duration until the next reconnect attempt, with exponential backoff up to 60 seconds and jitter inside the cap), `Unlinked` (terminal on close `4003` or HTTP `401`/`404`), or `Replaced` (terminal on close `4001` so two instances never enter a reconnect storm). Each session carries decrypted `incoming` and application `outgoing` byte channels. A socket write to a relay that has stopped reading ends after 30 seconds, and at once on `Link::shutdown`; the link then reconnects or stops.
- `send_push` encrypts a notification for the device's Web Push keys (RFC 8291 `aes128gcm`) and asks Connect to deliver it. `Urgency` selects the RFC 8030 urgency value. Responses map distinctly: `2xx` to `Ok(PushOutcome::Sent { status })`, `410 push_subscription_gone` to `Ok(PushOutcome::SubscriptionGone)`, `404 push_subscription_not_found` / `400 invalid_push_endpoint` to `Ok(PushOutcome::Rejected)`, `401` to `Err(LinkError::Unlinked)`, `502 push_delivery_failed` to `Err(LinkError::DeliveryFailed)`, other `4xx` to `Err(LinkError::Rejected)`, and `3xx`/network/`5xx` to `Err(LinkError::Request)`.
- `Frame` and `CloseFrame` expose the relay's binary framing codec. `AccessPassVerifier` exposes offline verification backed by a process-wide `jti` replay cache and process start time, clamping `clock_skew` to `MAX_CLOCK_SKEW_SECS` (30 seconds). A pass is accepted once. The one exception (PROTOCOL.md §5.2 rule 14): when the link cannot hand the new session to the caller, because the `sessions` receiver is full or dropped, nothing was encrypted under it, so the pass is released and the device may present it again.

## Secret storage

`DeviceLogin`, `AccountSession`, `ComputerKeys`, `ComputerLink`, and `PushKeys` all implement `Serialize` and `Deserialize` so callers can persist them. **Serializing any of these types writes plaintext secret material** (`device_code`, `user_code`, `verification_uri_complete`, `token`, `private_key`, `credential`, `endpoint`, `p256dh`, `auth`). The caller is responsible for storing serialized output safely (for example in an OS keychain or 0600-permissioned file). Their `Debug` implementations redact secrets and their `Drop` implementations zeroize secret buffers in memory.

## Verification

- `cargo test -p zerohead-link` uses the committed Connect vectors and in-process loopback stand-ins for the service. `connect/protocol/vectors/device-session.json` was produced by the device library (`connect/device`); this crate opens it and must seal the same reply frames.
- `pnpm --dir connect interop` runs this crate against the real Connect service in the local Workers runtime and the real device library. The computer in that run is `examples/interop_computer.rs`. `connect/README.md` lists what the run checks.

The crate has not been run against a deployed Connect service. The Connect E2EE design itself is explicitly not independently security reviewed.
