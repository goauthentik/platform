//! Hands sysd an authorization to authorize the right on.

use eyre::Result;
use security_framework::authorization::Authorization;

use super::Mechanism;

/// sysd authorizes the right on our authorization, with the dialog in our session, as
/// in Apple's `EvenBetterAuthorizationSample`. The authorization must stay alive until
/// sysd answered.
pub(super) struct Client(Authorization);

impl Client {
    pub(super) fn new() -> Result<Self> {
        Ok(Self(Authorization::default()?))
    }
}

impl Mechanism for Client {
    fn step(&mut self, _input: Option<&[u8]>) -> Result<(Vec<u8>, bool)> {
        let form = self.0.make_external_form()?;
        let token = form
            .bytes
            .iter()
            .map(|b| u8::from_ne_bytes(b.to_ne_bytes()))
            .collect();
        Ok((token, false))
    }
}
