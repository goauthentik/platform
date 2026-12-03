# authentik mobile

Native iOS (SwiftUI) and Android (Kotlin) apps for push MFA and notifications, on a shared
Rust core (`core/`, exposed via uniffi).

- iOS: `make ios-core ios-project`, then open `ios/authentik.xcodeproj`. Put `GoogleService-Info.plist` into `ios/App/` first.
- Android: `make android-build` (runs in docker). Put `google-services.json` into `android/app/` first.

Generate bindings: `cargo run -p ak-mobile-core --bin uniffi-bindgen -- generate --library <built lib> --language swift|kotlin --out-dir <dir>`

## Contract

Builds on [cloud-gateway](https://github.com/goauthentik/cloud-gateway)'s `authenticators/mobile` API.
Everything below lives under `{instance}/api/v3/authenticators/mobile/{uuid}/`, using `Authorization: Bearer <token>`.

| Endpoint | Change vs cloud-gateway |
|---|---|
| `POST enrollment_callback/` | Called with the one-time QR token. Body adds `signing_key` (base64 DER SPKI, P-256, hardware-backed), `encryption_key` (base64 X25519), `firebase_key` and `firebase_installation_id` (the Firebase Installation ID, stored for FCM's move from tokens to FIDs; not sent to the relay yet). Returns `{token, username, brand_title, brand_icon, agent_token, endpoint_device}`: the device token used for all other calls, plus the enrolling user and the instance brand (`brand_icon` is the absolute favicon URL, or null). When the stage links an agent connector, the phone is also an endpoint device: `agent_token` is its agent device token and `endpoint_device` its uuid (both null otherwise). |
| `POST /api/v3/endpoints/agents/connectors/check_in/` | The agent connector's check-in, with `Authorization: Bearer+agent <agent_token>` and the phone's facts (`ak-platform-facts`' `mobile::gather`, built without osquery). Sent on launch and refresh. |
| `POST set_notification_key/` | `{firebase_key, firebase_installation_id}`. |
| `GET challenge/?tx_id=` | **New.** Returns `{tx_id, nonce, title, body, client_ip?, geo?: {lat, long, city?, country?}, extra, number_choices, number_input, expires_at}`. Non-empty `number_choices`: pick one; `number_input`: type the number; neither: accept/deny. 404 means unknown, expired or answered. |
| `GET pending/` | **New.** Array of challenges (same shape as `challenge/`) still waiting for this device, newest first; `[]` if none. For pushes that never arrived. |
| `POST receive_response/` | Body is `{tx_id, nonce, status: accept\|deny\|report, number?}`. The `X-Authentik-Signature` header carries a base64 DER ECDSA-SHA256 signature over the raw body bytes, made with the enrolled signing key. `wait` was removed. |

- **Status codes:** 401 on any device endpoint means the device was deleted or its token revoked (enroll again); 404 on `challenge/` and `receive_response/` means the request is unknown, expired or already answered (by this or another of the user's devices).
- **Enrollment QR:** `authentik://enroll?url=<https instance>&device=<uuid>&token=<one-time token>`.
- **Push:** an FCM data message with base64 fields `enc` and `ct`. They are HPKE base mode with DHKEM(X25519, HKDF-SHA256), HKDF-SHA256 and ChaCha20-Poly1305, `info = "authentik mobile push v1"` and empty aad. The plaintext is `{kind: mfa|notification, tx_id, title, body}`. For `mfa` the push only says that a request is waiting and the app fetches the details from `challenge/`; a `notification` is shown as is.
