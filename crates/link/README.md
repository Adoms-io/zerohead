# zerohead-link

`zerohead-link` is the Rust computer-side client for zerohead Connect. It handles device-code sign-in, computer registration and unlinking, the outbound computer relay socket, offline access-pass checks, HPKE sessions with connected devices, and encrypted Web Push payloads.

## API

- `ConnectConfig::new(base_url)` configures the hosted Connect origin.
- `start_device_login` returns a `DeviceLogin` with the verification URL and user code. `poll_device_login` waits for the advertised interval and returns `Pending`, `SlowDown`, `Approved`, `Denied`, or `Expired`.
- `generate_computer_keys`, `register_computer`, and `unlink_computer` manage the computer's long-lived key and Connect registration. `unlink_computer` requires the account session because the service's DELETE route rejects computer credentials. `ComputerKeys`, `AccountSession`, and `ComputerLink` can be serialized by the caller; their `Debug` output redacts credentials and private keys.
- `Link::start` reconnects to the relay and returns a receiver for authenticated `Session`s. Implement `DevicePins` to persist device public keys. Each session carries decrypted incoming and application outgoing byte channels.
- `send_push` encrypts a notification for the device's Web Push keys and asks Connect to deliver it. `Urgency` selects the RFC 8030 urgency value.
- `Frame` and `CloseFrame` expose the relay's binary framing codec. `AccessPassVerifier` exposes offline verification; the relay owns the HPKE channel lifecycle so it can enforce the required check order.

## Verification limits

The crate has not been exercised against a live Connect deployment. Tests use the committed Connect vectors and local in-process services only. The Connect E2EE design itself is explicitly not independently security reviewed. The account and relay behavior should receive broader loopback integration tests before the crate is used as a production client.
