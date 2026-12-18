//! RFC 9449 `DPoP` (Demonstrating Proof-of-Possession), as required by
//! authentik's `OpenID` Key Binding feature.
//!
//! Only what callers without the key need lives here; proofs are signed in
//! `ak-agent`, which holds the profile keys.

use eyre::Result;

/// JOSE `typ` header value for `DPoP` proof JWTs (RFC 9449 section 4.2).
pub const DPOP_JWT_TYP: &str = "dpop+jwt";

/// Produces a `DPoP` proof for a single request, without exposing whatever key
/// material (or lack thereof) backs it.
///
/// The device flow in [`crate::oauth::device_flow`] runs from `ak-cli`, which
/// never holds a `DPoP` key itself — `DPoP` keys live in `ak-agent` (and may be
/// hardware-backed, i.e. non-exportable). Implementations there proxy this
/// call over gRPC to whichever process actually holds the key; `ak_agent::dpop::LocalDpopProver`
/// is the trivial implementation for callers (like `ak-agent`'s own token
/// refresh) that already hold the key locally.
#[tonic::async_trait]
pub trait DpopProver: Send + Sync {
    async fn prove(&self, htm: &str, htu: &str, code_for_c_s256: Option<&str>) -> Result<String>;
}
