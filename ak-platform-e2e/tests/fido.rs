//! Local login with a FIDO2 security key that has a PIN set, while authentik asks for user
//! verification (goauthentik/platform#1929).
//!
//! The key is a soft-fido2 authenticator behind a UHID device created by this process. UHID is
//! host-global, so its hidraw node is created in the (privileged) test machine by hand.
#![cfg(target_os = "linux")]

use std::{
    collections::HashMap,
    fs,
    path::Path,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use ak_flow_executor::executor::{FlowError, FlowExecutor, Solver};
use ak_platform_e2e::{
    TestMachine, admin_api_config, assert_no_apparmor_denials, cleanup_hosts,
    container_authentik_url, is_ci, join_domain, must_exec, test_init,
};
use authentik_client::{
    apis::{core_api, stages_api},
    models::{
        AuthenticatorWebAuthnChallengeResponseRequest, ChallengeTypes,
        FlowChallengeResponseRequest, PatchedAuthenticatorValidateStageRequest,
        UserPasswordSetRequest, UserRequest, UserVerificationEnum,
    },
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use p256::elliptic_curve::sec1::ToEncodedPoint as _;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use soft_fido2::{
    Authenticator, AuthenticatorCallbacks, AuthenticatorConfig, AuthenticatorOptions, Credential,
    CredentialBackupState, CredentialKey, CredentialRef, Extensions, RelyingParty, UpResult, User,
    UvResult,
};
use soft_fido2_ctap::SecBytes;
use soft_fido2_transport::{Cmd, CommandHandler, CtapHidHandler, Packet, UhidDevice};
use uuid::Uuid;

const PIN: &str = "424242";

type Store = Arc<Mutex<Vec<Credential>>>;

struct KeyCallbacks(Store);

impl AuthenticatorCallbacks for KeyCallbacks {
    fn request_up(&self, _: &str, _: Option<&str>, _: &str) -> soft_fido2::Result<UpResult> {
        Ok(UpResult::Accepted)
    }

    // Only the PIN may verify the user.
    fn request_uv(&self, _: &str, _: Option<&str>, _: &str) -> soft_fido2::Result<UvResult> {
        Ok(UvResult::Denied)
    }

    fn write_credential(&self, cred: &CredentialRef) -> soft_fido2::Result<()> {
        let mut store = self.0.lock().unwrap();
        store.retain(|c| c.id != cred.id);
        store.push(cred.to_owned());
        Ok(())
    }

    fn read_credential(&self, cred_id: &[u8]) -> soft_fido2::Result<Option<Credential>> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .iter()
            .find(|c| c.id == cred_id)
            .cloned())
    }

    fn delete_credential(&self, cred_id: &[u8]) -> soft_fido2::Result<()> {
        self.0.lock().unwrap().retain(|c| c.id != cred_id);
        Ok(())
    }

    fn list_credentials(
        &self,
        rp_id: &str,
        _: Option<&[u8]>,
    ) -> soft_fido2::Result<Vec<Credential>> {
        let store = self.0.lock().unwrap();
        Ok(store.iter().filter(|c| c.rp.id == rp_id).cloned().collect())
    }

    fn enumerate_rps(&self) -> soft_fido2::Result<Vec<(String, Option<String>, usize)>> {
        Ok(vec![])
    }

    fn credential_count(&self) -> soft_fido2::Result<usize> {
        Ok(self.0.lock().unwrap().len())
    }

    // PIN tokens are only valid with a real clock.
    fn get_timestamp_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
    }
}

struct KeyHandler(Authenticator<KeyCallbacks>);

impl CommandHandler for KeyHandler {
    fn handle_command(&mut self, cmd: Cmd, data: &[u8]) -> soft_fido2_transport::Result<Vec<u8>> {
        if cmd != Cmd::Cbor {
            return Err(soft_fido2_transport::Error::InvalidCommand);
        }
        let mut response = Vec::new();
        self.0
            .handle(data, &mut response)
            .map_err(|e| soft_fido2_transport::Error::Other(format!("{e:?}")))?;
        Ok(response)
    }
}

/// A virtual security key with [`PIN`] set, served until the test process exits.
struct VirtualKey {
    store: Store,
    /// hidraw node name, e.g. `hidraw0`
    node: String,
    /// `major:minor`
    dev: String,
}

impl VirtualKey {
    fn start() -> Self {
        let store = Store::default();
        Authenticator::<KeyCallbacks>::set_pin_hash(&Sha256::digest(PIN));
        let config = AuthenticatorConfig::builder()
            .options(AuthenticatorOptions::new())
            .force_resident_keys(false)
            .build();
        let auth = Authenticator::with_config(KeyCallbacks(Arc::clone(&store)), config)
            .expect("authenticator");

        let name = format!("ak-e2e-{}", Uuid::new_v4().simple());
        let device = UhidDevice::create_fido_device_with_ids(Some(&name), None, None, None)
            .expect("create UHID device");
        let mut handler = CtapHidHandler::new(KeyHandler(auth));
        thread::spawn(move || {
            loop {
                let mut buf = [0u8; 64];
                match device.read_packet(&mut buf) {
                    Ok(Some(_)) => match handler.process_packet(Packet::from_bytes(buf)) {
                        Ok(packets) => {
                            for p in packets {
                                if let Err(e) = device.write_packet(p.as_bytes()) {
                                    tracing::warn!("virtual key: write failed: {e:?}");
                                }
                            }
                        }
                        Err(e) => tracing::warn!("virtual key: bad packet: {e:?}"),
                    },
                    Ok(None) => thread::sleep(Duration::from_millis(5)),
                    Err(e) => {
                        tracing::warn!("virtual key: read failed: {e:?}");
                        thread::sleep(Duration::from_millis(5));
                    }
                }
            }
        });

        let (node, dev) = find_hidraw(&name);
        Self { store, node, dev }
    }

    /// Makes the key's hidraw node available in the test machine. A privileged container
    /// copies the host's device nodes when it starts, so this is only needed for one started
    /// before the key.
    async fn attach(&self, tm: &TestMachine) {
        let (major, minor) = self.dev.split_once(':').expect("major:minor");
        let node = &self.node;
        must_exec(
            tm,
            &format!("test -e /dev/{node} || mknod /dev/{node} c {major} {minor}"),
            &[],
        )
        .await
        .expect("mknod hidraw");
    }
}

fn find_hidraw(name: &str) -> (String, String) {
    let needle = format!("HID_NAME={name}");
    for _ in 0..50 {
        for entry in fs::read_dir("/sys/class/hidraw").into_iter().flatten() {
            let path = entry.expect("hidraw entry").path();
            let uevent = fs::read_to_string(path.join("device/uevent")).unwrap_or_default();
            if uevent.lines().any(|l| l == needle) {
                let dev = fs::read_to_string(path.join("dev")).expect("hidraw dev");
                let node = path.file_name().unwrap().to_string_lossy().into_owned();
                return (node, dev.trim().to_owned());
            }
        }
        thread::sleep(Duration::from_millis(100));
    }
    panic!("no hidraw node for {name}");
}

/// Answers the WebAuthn setup stage like a browser would, with a new key pair that is then
/// stored on the virtual key.
struct WebauthnSetupSolver {
    store: Store,
    origin: String,
}

impl Solver for WebauthnSetupSolver {
    fn component(&self) -> String {
        "ak-stage-authenticator-webauthn".to_owned()
    }

    fn solve(
        &self,
        ct: ChallengeTypes,
        _: HashMap<String, String>,
    ) -> Result<FlowChallengeResponseRequest, FlowError> {
        let ChallengeTypes::AkStageAuthenticatorWebauthn(ch) = ct else {
            return Err(FlowError::Other(eyre::eyre!("unexpected challenge")));
        };
        let reg = &ch.registration;
        let rp_id = reg["rp"]["id"].as_str().expect("rp.id");
        let challenge = reg["challenge"].as_str().expect("challenge");
        let user_id = URL_SAFE_NO_PAD
            .decode(reg["user"]["id"].as_str().expect("user.id"))
            .expect("user.id base64");

        let cred_id = Uuid::new_v4().as_bytes().to_vec();
        let secret = p256::SecretKey::from_slice(&Sha256::digest(Uuid::new_v4().as_bytes()))
            .expect("secret key");
        let point = secret.public_key().to_encoded_point(false);

        // COSE_Key {1: 2 (EC2), 3: -7 (ES256), -1: 1 (P-256), -2: x, -3: y}
        let mut cose = vec![0xa5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21, 0x58, 0x20];
        cose.extend_from_slice(point.x().expect("x"));
        cose.extend_from_slice(&[0x22, 0x58, 0x20]);
        cose.extend_from_slice(point.y().expect("y"));

        let mut auth_data = Sha256::digest(rp_id).to_vec();
        auth_data.push(0x45); // UP | UV | AT
        auth_data.extend_from_slice(&0u32.to_be_bytes()); // sign count
        auth_data.extend_from_slice(&[0; 16]); // AAGUID
        auth_data.extend_from_slice(&u16::try_from(cred_id.len()).unwrap().to_be_bytes());
        auth_data.extend_from_slice(&cred_id);
        auth_data.extend_from_slice(&cose);

        // {"fmt": "none", "attStmt": {}, "authData": h'...'}
        let mut attestation = b"\xa3\x63fmt\x64none\x67attStmt\xa0\x68authData\x58".to_vec();
        attestation.push(u8::try_from(auth_data.len()).unwrap());
        attestation.extend_from_slice(&auth_data);

        let client_data = json!({
            "type": "webauthn.create",
            "challenge": challenge,
            "origin": self.origin,
        })
        .to_string();

        self.store.lock().unwrap().push(Credential {
            id: cred_id.clone(),
            rp: RelyingParty {
                id: rp_id.to_owned(),
                name: None,
            },
            user: User {
                id: user_id,
                name: None,
                display_name: None,
            },
            sign_count: 0,
            alg: -7,
            key: CredentialKey::software(SecBytes::from_slice(&secret.to_bytes())),
            created: 0,
            discoverable: false,
            backup_state: CredentialBackupState::NotEligible,
            extensions: Extensions::default(),
        });

        let id = URL_SAFE_NO_PAD.encode(&cred_id);
        let Value::Object(response) = json!({
            "id": id,
            "rawId": id,
            "type": "public-key",
            "clientExtensionResults": {},
            "response": {
                "clientDataJSON": URL_SAFE_NO_PAD.encode(client_data),
                "attestationObject": URL_SAFE_NO_PAD.encode(attestation),
            },
        }) else {
            unreachable!()
        };
        Ok(FlowChallengeResponseRequest::AkStageAuthenticatorWebauthn(
            AuthenticatorWebAuthnChallengeResponseRequest {
                component: Some(self.component()),
                response: response.into_iter().collect(),
            },
        ))
    }
}

async fn set_user_verification(uv: UserVerificationEnum) {
    let cfg = admin_api_config();
    let stages = stages_api::stages_authenticator_validate_list(
        &cfg,
        None,
        Some("default-authentication-mfa-validation"),
        None,
        None,
        None,
        None,
        None,
    )
    .await
    .expect("list validate stages");
    let pk = stages
        .results
        .first()
        .expect("validate stage")
        .pk
        .to_string();
    stages_api::stages_authenticator_validate_partial_update(
        &cfg,
        &pk,
        Some(PatchedAuthenticatorValidateStageRequest {
            webauthn_user_verification: Some(uv),
            ..PatchedAuthenticatorValidateStageRequest::new()
        }),
    )
    .await
    .expect("set user verification");
}

/// Tests requiring an enterprise license; skipped by the `no-enterprise` nextest profile.
mod enterprise {
    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn test_local_login_fido2_pin() {
        test_init();
        if !Path::new("/dev/uhid").exists() {
            assert!(!is_ci(), "/dev/uhid is required in CI");
            tracing::warn!("skipping: no /dev/uhid");
            return;
        }
        let key = VirtualKey::start();

        // A user of its own: a security key on akadmin would put every other test through MFA.
        let username = format!("fido-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let password = Uuid::new_v4().to_string();
        let cfg = admin_api_config();
        let admins = core_api::core_groups_list(
            &cfg,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some("authentik Admins"),
            None,
            None,
            None,
            None,
        )
        .await
        .expect("list groups");
        let user = core_api::core_users_create(
            &cfg,
            UserRequest {
                groups: Some(vec![admins.results.first().expect("admins group").pk]),
                ..UserRequest::new(username.clone(), username.clone())
            },
        )
        .await
        .expect("create user");
        core_api::core_users_set_password_create(
            &cfg,
            user.pk,
            UserPasswordSetRequest::new(password.clone()),
        )
        .await
        .expect("set password");

        // Enroll against the URL the test machine uses: it determines the WebAuthn rpId.
        let ak_url = container_authentik_url();
        let mut login = FlowExecutor::builder()
            .base_url(format!("{ak_url}/api/v3"))
            .flow("default-authentication-flow")
            .with_answer("ak-stage-identification", &username)
            .set_secrets(&password, false)
            .build()
            .await
            .expect("login flow");
        login.execute().await.expect("login");
        let mut setup = FlowExecutor::builder()
            .base_url(format!("{ak_url}/api/v3"))
            .flow("default-authenticator-webauthn-setup")
            .cookie_jar(login.cookie_jar())
            .with_solver(WebauthnSetupSolver {
                store: Arc::clone(&key.store),
                origin: ak_url.clone(),
            })
            .build()
            .await
            .expect("webauthn setup flow");
        setup.execute().await.expect("webauthn setup");

        let tm = TestMachine::new().await.expect("test machine");
        key.attach(&tm).await;
        join_domain(&tm).await.expect("join domain");

        for uv in [
            UserVerificationEnum::Preferred,
            UserVerificationEnum::Required,
        ] {
            set_user_verification(uv).await;
            let output = must_exec(
                &tm.container,
                "printf '%s\\n%s\\n' \"$AK_LOGIN_PW\" \"$AK_PIN\" | pamtester login \"$AK_USER\" \
                 authenticate",
                &[
                    ("AK_LOGIN_PW", &password),
                    ("AK_PIN", PIN),
                    ("AK_USER", &username),
                ],
            )
            .await
            .unwrap_or_else(|e| panic!("login with user verification {uv}: {e:#}"));
            assert!(
                output.contains("Input Security key PIN"),
                "expected a PIN prompt with user verification {uv}, got: {output}"
            );
            assert!(
                output.contains("successfully authenticated"),
                "expected successful login with user verification {uv}, got: {output}"
            );
        }
        set_user_verification(UserVerificationEnum::Preferred).await;

        assert_no_apparmor_denials(&tm.container)
            .await
            .expect("no apparmor denials");

        core_api::core_users_destroy(&cfg, user.pk)
            .await
            .expect("delete user");
        cleanup_hosts().await.expect("cleanup");
    }
}
