use crate::{ComputerKeys, LinkError, b64};
use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hpke::{
    Deserializable, OpModeR, Serializable,
    aead::AesGcm256,
    kdf::HkdfSha256,
    kem::{DhP256HkdfSha256, Kem},
    setup_receiver,
};
use p256::{
    EncodedPoint,
    ecdsa::{Signature, VerifyingKey, signature::Verifier},
    elliptic_curve::sec1::ToEncodedPoint,
};
use rand::rngs::OsRng;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};
use zeroize::{Zeroize, Zeroizing};

type KemSuite = DhP256HkdfSha256;
type HpkeReceiver = hpke::aead::AeadCtxR<AesGcm256, HkdfSha256, KemSuite>;

/// Maximum allowed clock skew in seconds for access-pass verification.
pub const MAX_CLOCK_SKEW_SECS: u64 = 30;

struct ProcessReplayState {
    started_at: u64,
    replay: Mutex<HashMap<String, u64>>,
}

static PROCESS_REPLAY: OnceLock<ProcessReplayState> = OnceLock::new();

fn process_replay_state() -> &'static ProcessReplayState {
    PROCESS_REPLAY.get_or_init(|| ProcessReplayState {
        started_at: now_secs(),
        replay: Mutex::new(HashMap::new()),
    })
}

pub fn generate_computer_keys() -> ComputerKeys {
    let (sk, pk) = KemSuite::gen_keypair(&mut OsRng);
    ComputerKeys {
        private_key: sk.to_bytes().to_vec(),
        public_key: pk.to_bytes().to_vec(),
    }
}

pub(crate) fn generate_device_key_bytes() -> (Vec<u8>, Vec<u8>) {
    let (sk, pk) = KemSuite::gen_keypair(&mut OsRng);
    (sk.to_bytes().to_vec(), pk.to_bytes().to_vec())
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn derive_p256_keypair_bytes(ikm: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let (sk, pk) = KemSuite::derive_keypair(ikm);
    (sk.to_bytes().to_vec(), pk.to_bytes().to_vec())
}

pub(crate) fn validate_p256_public_key(
    bytes: &[u8],
) -> Result<<KemSuite as Kem>::PublicKey, LinkError> {
    if bytes.len() != 65 || bytes[0] != 0x04 {
        return Err(LinkError::Crypto);
    }
    <KemSuite as Kem>::PublicKey::from_bytes(bytes).map_err(|_| LinkError::Crypto)
}

pub(crate) fn validate_p256_keypair(
    private_key: &[u8],
    public_key: &[u8],
) -> Result<(), LinkError> {
    if private_key.len() != 32 {
        return Err(LinkError::Crypto);
    }
    let secret = p256::SecretKey::from_slice(private_key).map_err(|_| LinkError::Crypto)?;
    let expected_pub = secret.public_key().to_encoded_point(false);
    if expected_pub.as_bytes() != public_key {
        return Err(LinkError::Crypto);
    }
    validate_p256_public_key(public_key)?;
    <KemSuite as Kem>::PrivateKey::from_bytes(private_key).map_err(|_| LinkError::Crypto)?;
    Ok(())
}

#[cfg(test)]
pub(crate) fn key_from_ikm(ikm: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let (sk, pk) = KemSuite::derive_keypair(ikm);
    (sk.to_bytes().to_vec(), pk.to_bytes().to_vec())
}

pub(crate) fn hash_b64(bytes: &[u8]) -> String {
    b64(&Sha256::digest(bytes))
}

pub struct SecureChannel {
    receiver: Option<HpkeReceiver>,
    c2d_key: [u8; 32],
    c2d_nonce: [u8; 12],
    expected_d2c_seq: u64,
    next_c2d_seq: u64,
    failed: bool,
}

pub(crate) struct PendingSecureChannel {
    receiver: Option<HpkeReceiver>,
}

pub(crate) struct OpenedHandshake {
    pub pending: PendingSecureChannel,
    pub plaintext: Zeroizing<Vec<u8>>,
    pub public_key: Vec<u8>,
    pub device_pub_hash: String,
}

impl PendingSecureChannel {
    #[cfg(test)]
    pub(crate) fn empty_for_test() -> Self {
        Self { receiver: None }
    }

    pub(crate) fn finish(mut self) -> Result<SecureChannel, LinkError> {
        let receiver = self.receiver.take().ok_or(LinkError::Crypto)?;
        let mut key = [0u8; 32];
        let mut nonce = [0u8; 12];
        if receiver
            .export(b"zerohead-connect-e2ee-v1-c2d-key", &mut key)
            .is_err()
        {
            key.zeroize();
            nonce.zeroize();
            return Err(LinkError::Crypto);
        }
        if receiver
            .export(b"zerohead-connect-e2ee-v1-c2d-nonce", &mut nonce)
            .is_err()
        {
            key.zeroize();
            nonce.zeroize();
            return Err(LinkError::Crypto);
        }
        Ok(SecureChannel {
            receiver: Some(receiver),
            c2d_key: key,
            c2d_nonce: nonce,
            expected_d2c_seq: 1,
            next_c2d_seq: 0,
            failed: false,
        })
    }
}

impl SecureChannel {
    pub(crate) fn open_handshake(
        keys: &ComputerKeys,
        computer_id: &str,
        frame: &[u8],
    ) -> Result<OpenedHandshake, LinkError> {
        // Step 1 (§7.3): frame & key structure check, including SHA-256(pkS) before decryption.
        if frame.len() < 147 || frame[0] != 1 {
            return Err(LinkError::Crypto);
        }
        let enc = &frame[1..66];
        let pk_s_bytes = &frame[66..131];
        if enc[0] != 4 || pk_s_bytes[0] != 4 {
            return Err(LinkError::Crypto);
        }
        let pk_s =
            <KemSuite as Kem>::PublicKey::from_bytes(pk_s_bytes).map_err(|_| LinkError::Crypto)?;
        let enc_key =
            <KemSuite as Kem>::EncappedKey::from_bytes(enc).map_err(|_| LinkError::Crypto)?;
        let device_pub_hash = hash_b64(pk_s_bytes);

        // Step 2 (§7.3): HPKE mode_auth setup & decryption.
        let sk_r = <KemSuite as Kem>::PrivateKey::from_bytes(keys.private_key_bytes())
            .map_err(|_| LinkError::Crypto)?;
        let info = format!("zerohead-connect-e2ee-v1:{computer_id}");
        let mut ctx = setup_receiver::<AesGcm256, HkdfSha256, KemSuite>(
            &OpModeR::Auth(pk_s),
            &sk_r,
            &enc_key,
            info.as_bytes(),
        )
        .map_err(|_| LinkError::Crypto)?;
        let pt = Zeroizing::new(
            ctx.open(&frame[131..], &frame[..131])
                .map_err(|_| LinkError::Crypto)?,
        );
        Ok(OpenedHandshake {
            pending: PendingSecureChannel {
                receiver: Some(ctx),
            },
            plaintext: pt,
            public_key: pk_s_bytes.to_vec(),
            device_pub_hash,
        })
    }

    pub fn open_device_message(&mut self, frame: &[u8]) -> Result<Vec<u8>, LinkError> {
        if self.failed || frame.len() < 24 || frame.len() > 1_048_576 {
            return self.fail();
        }
        let Ok(seq_bytes) = frame[..8].try_into() else {
            return self.fail();
        };
        let seq = u64::from_be_bytes(seq_bytes);
        if seq != self.expected_d2c_seq {
            return self.fail();
        }
        let mut aad = [0u8; 10];
        aad[0] = 1;
        aad[1] = 0;
        aad[2..].copy_from_slice(&frame[..8]);
        let Some(receiver) = self.receiver.as_mut() else {
            return self.fail();
        };
        match receiver.open(&frame[8..], &aad) {
            Ok(mut pt) => {
                let Some(next_seq) = self.expected_d2c_seq.checked_add(1) else {
                    pt.zeroize();
                    return self.fail();
                };
                self.expected_d2c_seq = next_seq;
                Ok(pt)
            }
            Err(_) => self.fail(),
        }
    }

    pub fn seal_computer_message(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, LinkError> {
        if self.failed || plaintext.len() > 1_048_552 {
            return self.fail();
        }
        let seq = self.next_c2d_seq;
        let Some(next_seq) = seq.checked_add(1) else {
            return self.fail();
        };
        let seq_bytes = seq.to_be_bytes();
        let mut nonce = self.c2d_nonce;
        for (i, b) in seq_bytes.iter().enumerate() {
            nonce[i + 4] ^= b;
        }
        let mut aad = [0u8; 10];
        aad[0] = 1;
        aad[1] = 1;
        aad[2..].copy_from_slice(&seq_bytes);
        let Ok(cipher) = Aes256Gcm::new_from_slice(&self.c2d_key) else {
            nonce.zeroize();
            return self.fail();
        };
        let Ok(ct) = cipher.encrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: plaintext,
                aad: &aad,
            },
        ) else {
            nonce.zeroize();
            return self.fail();
        };
        nonce.zeroize();
        self.next_c2d_seq = next_seq;
        let mut out = Vec::with_capacity(8 + ct.len());
        out.extend_from_slice(&seq_bytes);
        out.extend_from_slice(&ct);
        Ok(out)
    }

    fn fail<T>(&mut self) -> Result<T, LinkError> {
        self.failed = true;
        // `hpke` 0.12 `AeadCtxR` has no `Zeroize` and no wipe. Dropping it wipes
        // the exporter secret, base nonce, and sequence counter via their field
        // `Drop`s. The AES-GCM key schedule is not wiped: `hpke` does not enable
        // `aes-gcm`'s `zeroize` feature. `DeviceCrypto::wipe` has the same limit.
        self.receiver.take();
        self.c2d_key.zeroize();
        self.c2d_nonce.zeroize();
        Err(LinkError::Crypto)
    }

    #[cfg(test)]
    pub(crate) fn force_sequences_for_test(&mut self, d2c: u64, c2d: u64) {
        self.expected_d2c_seq = d2c;
        self.next_c2d_seq = c2d;
    }

    #[cfg(test)]
    pub(crate) fn is_wiped_for_test(&self) -> bool {
        self.failed
            && self.receiver.is_none()
            && self.c2d_key == [0u8; 32]
            && self.c2d_nonce == [0u8; 12]
    }
}
impl Drop for SecureChannel {
    fn drop(&mut self) {
        self.receiver.take();
        self.c2d_key.zeroize();
        self.c2d_nonce.zeroize();
    }
}

#[derive(Clone, Debug)]
pub struct AccessPassBindings<'a> {
    pub expected_issuer: &'a str,
    pub expected_computer_id: &'a str,
    pub expected_user_id: &'a str,
    pub expected_device_id: &'a str,
    pub expected_device_pub_hash: &'a str,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Jwk {
    #[serde(default)]
    pub kty: String,
    #[serde(default)]
    pub crv: String,
    #[serde(default)]
    pub kid: String,
    #[serde(default)]
    pub x: String,
    #[serde(default)]
    pub y: String,
    pub alg: Option<String>,
    #[serde(rename = "use")]
    pub use_: Option<String>,
}

/// Offline verifier for Connect access passes.
///
/// The `jti` replay cache and process start timestamp are shared process-wide
/// across all `AccessPassVerifier` and `Link` instances, implementing §5.2 rule
/// 14 and §7.3 step 3.
pub struct AccessPassVerifier {
    state: &'static ProcessReplayState,
}
impl Default for AccessPassVerifier {
    fn default() -> Self {
        Self::new()
    }
}
impl AccessPassVerifier {
    pub fn new() -> Self {
        Self {
            state: process_replay_state(),
        }
    }

    #[cfg(test)]
    pub(crate) fn process_started_secs() -> u64 {
        process_replay_state().started_at
    }

    /// Verify an access pass against all 14 mandatory rules.
    ///
    /// `skew` is clamped to [`MAX_CLOCK_SKEW_SECS`] (30 seconds) so callers
    /// cannot accidentally disable expiry, not-yet-valid, or process-start
    /// checks.
    pub fn verify(
        &self,
        token: &str,
        jwks: &[Jwk],
        bindings: &AccessPassBindings<'_>,
        now: u64,
        skew: u64,
    ) -> Result<(), LinkError> {
        self.verify_returning_jti(token, jwks, bindings, now, skew)
            .map(|_| ())
    }

    pub(crate) fn verify_returning_jti(
        &self,
        token: &str,
        jwks: &[Jwk],
        bindings: &AccessPassBindings<'_>,
        now: u64,
        skew: u64,
    ) -> Result<String, LinkError> {
        let skew = skew.min(MAX_CLOCK_SKEW_SECS);
        if bindings.expected_issuer.is_empty()
            || bindings.expected_computer_id.is_empty()
            || bindings.expected_user_id.is_empty()
            || bindings.expected_device_id.is_empty()
            || bindings.expected_device_pub_hash.len() != 43
        {
            return Err(LinkError::Rejected);
        }
        let pieces: Vec<&str> = token.split('.').collect();
        if pieces.len() != 3 || pieces.iter().any(|x| x.is_empty()) {
            return Err(LinkError::Rejected);
        }
        let header_bytes = Zeroizing::new(decode(pieces[0])?);
        let mut claims_bytes = Zeroizing::new(decode(pieces[1])?);
        let header: Value =
            serde_json::from_slice(&header_bytes).map_err(|_| LinkError::Rejected)?;
        if !header.is_object() {
            return Err(LinkError::Rejected);
        }
        let sig = decode(pieces[2])?;
        if sig.len() != 64 {
            return Err(LinkError::Rejected);
        }
        // `crit` present, including JSON null, is rejected. The header Value is
        // dropped as soon as alg, typ, and kid have been copied out.
        if header.get("crit").is_some() {
            return Err(LinkError::Rejected);
        }
        let alg_ok = header.get("alg").and_then(Value::as_str) == Some("ES256");
        let typ_ok = header.get("typ").and_then(Value::as_str) == Some("zerohead-access-pass+jwt");
        let kid = header
            .get("kid")
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty())
            .map(str::to_owned);
        drop(header);
        drop(header_bytes);
        if !alg_ok || !typ_ok {
            return Err(LinkError::Rejected);
        }
        let kid = kid.ok_or(LinkError::Rejected)?;
        // Claims live in a zeroizing struct, not a `serde_json::Value` that
        // would keep a second copy of the payload until this function returns.
        let mut claims = parse_claims(&claims_bytes)?;
        claims_bytes.zeroize();
        drop(claims_bytes);
        let jwk = jwks
            .iter()
            .find(|k| {
                k.kid == kid
                    && k.kty == "EC"
                    && k.crv == "P-256"
                    && !k.x.is_empty()
                    && !k.y.is_empty()
                    && k.use_.as_deref().is_none_or(|v| v == "sig")
                    && k.alg.as_deref().is_none_or(|v| v == "ES256")
            })
            .ok_or(LinkError::Rejected)?;
        let x = decode(&jwk.x)?;
        let y = decode(&jwk.y)?;
        if x.len() != 32 || y.len() != 32 {
            return Err(LinkError::Rejected);
        }
        let mut point = Vec::with_capacity(65);
        point.push(4);
        point.extend_from_slice(&x);
        point.extend_from_slice(&y);
        let point = EncodedPoint::from_bytes(point).map_err(|_| LinkError::Rejected)?;
        let verifying =
            VerifyingKey::from_encoded_point(&point).map_err(|_| LinkError::Rejected)?;
        let signature = Signature::from_slice(&sig).map_err(|_| LinkError::Rejected)?;
        verifying
            .verify(
                format!("{}.{}", pieces[0], pieces[1]).as_bytes(),
                &signature,
            )
            .map_err(|_| LinkError::Rejected)?;
        if claims.iss != bindings.expected_issuer
            || claims.aud != bindings.expected_computer_id
            || claims.sub != bindings.expected_user_id
            || claims.sub.is_empty()
            || claims.device_id != bindings.expected_device_id
            || claims.device_id.is_empty()
            || claims.device_pub_hash != bindings.expected_device_pub_hash
            || claims.scope != "computer:connect"
        {
            return Err(LinkError::Rejected);
        }
        let iat = claims.iat;
        let exp = claims.exp;
        if exp <= iat
            || exp - iat > 300
            || now >= exp.saturating_add(skew)
            || iat > now.saturating_add(skew)
            || iat < self.state.started_at.saturating_sub(skew)
        {
            return Err(LinkError::Rejected);
        }
        if claims.jti.is_empty() {
            return Err(LinkError::Rejected);
        }
        let jti = claims.jti.clone();
        let mut replay = self.state.replay.lock().map_err(|_| LinkError::Crypto)?;
        let prune_before = now.min(now_secs());
        replay.retain(|_, expiry| *expiry > prune_before);
        if replay.contains_key(&jti) {
            return Err(LinkError::Rejected);
        }
        replay.insert(jti.clone(), exp.saturating_add(skew));
        claims.zeroize();
        Ok(jti)
    }

    pub(crate) fn rollback_jti(&self, jti: &str) {
        if let Ok(mut replay) = self.state.replay.lock() {
            replay.remove(jti);
        }
    }
}

pub(crate) fn parse_jwks_document(raw: &[u8]) -> Result<Vec<Jwk>, LinkError> {
    #[derive(Deserialize)]
    struct RawJwksDoc {
        keys: Vec<Value>,
    }
    let doc: RawJwksDoc = serde_json::from_slice(raw).map_err(|_| LinkError::InvalidResponse)?;
    let mut keys = Vec::new();
    for entry in doc.keys {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        if obj.get("kty").and_then(Value::as_str) != Some("EC")
            || obj.get("crv").and_then(Value::as_str) != Some("P-256")
        {
            continue;
        }
        if let Ok(jwk) = serde_json::from_value::<Jwk>(entry)
            && !jwk.kid.is_empty()
            && !jwk.x.is_empty()
            && !jwk.y.is_empty()
        {
            keys.push(jwk);
        }
    }
    Ok(keys)
}

#[derive(Deserialize, Zeroize)]
#[zeroize(drop)]
struct PassClaims {
    iss: String,
    aud: String,
    sub: String,
    device_id: String,
    device_pub_hash: String,
    scope: String,
    jti: String,
    #[serde(deserialize_with = "de_u64")]
    iat: u64,
    #[serde(deserialize_with = "de_u64")]
    exp: u64,
}

fn de_u64<'de, D>(deserializer: D) -> Result<u64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    json_integer(&value).ok_or_else(|| serde::de::Error::custom("expected integer"))
}

#[cfg(test)]
thread_local! {
    static PARSE_CLAIMS_CALLS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

fn parse_claims(bytes: &[u8]) -> Result<PassClaims, LinkError> {
    #[cfg(test)]
    PARSE_CLAIMS_CALLS.with(|calls| calls.set(calls.get().saturating_add(1)));
    serde_json::from_slice(bytes).map_err(|_| LinkError::Rejected)
}

#[cfg(test)]
pub(crate) fn take_parse_claims_calls() -> u32 {
    PARSE_CLAIMS_CALLS.with(|calls| calls.replace(0))
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn json_integer(value: &serde_json::Value) -> Option<u64> {
    let number = value.as_number()?;
    if let Some(integer) = number.as_u64() {
        return Some(integer);
    }

    // JSON permits integral values with a decimal or exponent spelling (for
    // example, 1764350000.0). Accept those when they are exactly representable
    // as an integer in the IEEE-754 safe range used by JSON consumers.
    let float = number.as_f64()?;
    const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
    (float.is_finite() && float >= 0.0 && float.fract() == 0.0 && float <= MAX_SAFE_INTEGER)
        .then_some(float as u64)
}

fn decode(input: &str) -> Result<Vec<u8>, LinkError> {
    URL_SAFE_NO_PAD
        .decode(input)
        .map_err(|_| LinkError::Rejected)
}

#[cfg(test)]
#[test]
fn pass_claims_zeroize_clears_jti() {
    let mut claims = PassClaims {
        iss: "iss".into(),
        aud: "aud".into(),
        sub: "sub".into(),
        device_id: "device".into(),
        device_pub_hash: "hash".into(),
        scope: "computer:connect".into(),
        jti: "secret-jti".into(),
        iat: 1,
        exp: 61,
    };
    claims.zeroize();
    assert!(claims.jti.is_empty());
}

/// The version byte of a sealed hook delivery (PROTOCOL.md §12.3).
const HOOK_SEAL_VERSION: u8 = 1;

fn hook_info(computer_id: &str) -> String {
    format!("zerohead-connect-hook-v1:{computer_id}")
}

#[derive(serde::Serialize, Deserialize)]
pub(crate) struct HookHeader {
    pub(crate) received_at: i64,
    pub(crate) webhook_id: Option<String>,
    pub(crate) webhook_timestamp: Option<String>,
    pub(crate) webhook_signature: Option<String>,
}

/// One opened hook delivery: what the service read, as it read it.
pub(crate) struct OpenedHook {
    pub(crate) received_at_ms: i64,
    pub(crate) webhook_id: Option<String>,
    pub(crate) webhook_timestamp: Option<String>,
    pub(crate) webhook_signature: Option<String>,
    pub(crate) body: Vec<u8>,
}

#[cfg(test)]
impl OpenedHook {
    pub(crate) fn header_for_test(&self) -> HookHeader {
        HookHeader {
            received_at: self.received_at_ms,
            webhook_id: self.webhook_id.clone(),
            webhook_timestamp: self.webhook_timestamp.clone(),
            webhook_signature: self.webhook_signature.clone(),
        }
    }
}

/// Opens a delivery the service sealed to this computer: HPKE base mode, single shot.
pub(crate) fn open_hook(
    keys: &ComputerKeys,
    computer_id: &str,
    sealed: &[u8],
) -> Result<OpenedHook, LinkError> {
    if sealed.len() < 1 + 65 + 16 + 4 || sealed[0] != HOOK_SEAL_VERSION || sealed[1] != 4 {
        return Err(LinkError::Crypto);
    }
    let enc = <KemSuite as Kem>::EncappedKey::from_bytes(&sealed[1..66])
        .map_err(|_| LinkError::Crypto)?;
    let sk_r = <KemSuite as Kem>::PrivateKey::from_bytes(keys.private_key_bytes())
        .map_err(|_| LinkError::Crypto)?;
    let plaintext = hpke::single_shot_open::<AesGcm256, HkdfSha256, KemSuite>(
        &OpModeR::Base,
        &sk_r,
        &enc,
        hook_info(computer_id).as_bytes(),
        &sealed[66..],
        &sealed[..1],
    )
    .map_err(|_| LinkError::Crypto)?;
    let header_len =
        u32::from_be_bytes(plaintext[..4].try_into().map_err(|_| LinkError::Crypto)?) as usize;
    let body_at = 4usize
        .checked_add(header_len)
        .filter(|end| *end <= plaintext.len())
        .ok_or(LinkError::Crypto)?;
    let header: HookHeader =
        serde_json::from_slice(&plaintext[4..body_at]).map_err(|_| LinkError::Crypto)?;
    Ok(OpenedHook {
        received_at_ms: header.received_at,
        webhook_id: header.webhook_id,
        webhook_timestamp: header.webhook_timestamp,
        webhook_signature: header.webhook_signature,
        body: plaintext[body_at..].to_vec(),
    })
}

/// Seals a delivery as the service does. Only the stand-in service and the tests seal.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn seal_hook(
    computer_public_key: &[u8],
    computer_id: &str,
    header: &HookHeader,
    body: &[u8],
) -> Result<Vec<u8>, LinkError> {
    let pk_r = <KemSuite as Kem>::PublicKey::from_bytes(computer_public_key)
        .map_err(|_| LinkError::Crypto)?;
    let header = serde_json::to_vec(header).map_err(|_| LinkError::Crypto)?;
    let mut plaintext = Vec::with_capacity(4 + header.len() + body.len());
    plaintext.extend_from_slice(&(header.len() as u32).to_be_bytes());
    plaintext.extend_from_slice(&header);
    plaintext.extend_from_slice(body);
    let (enc, ct) = hpke::single_shot_seal::<AesGcm256, HkdfSha256, KemSuite, _>(
        &hpke::OpModeS::Base,
        &pk_r,
        hook_info(computer_id).as_bytes(),
        &plaintext,
        &[HOOK_SEAL_VERSION],
        &mut OsRng,
    )
    .map_err(|_| LinkError::Crypto)?;
    let mut out = vec![HOOK_SEAL_VERSION];
    out.extend_from_slice(&enc.to_bytes());
    out.extend_from_slice(&ct);
    Ok(out)
}
