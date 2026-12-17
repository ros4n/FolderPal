use crate::{
    db,
    error::{Error, Result},
    report::{decode, hex},
    state::{AppState, Shared},
};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
use tauri::State;

const ISSUER: Option<&str> = option_env!("FOLDERPAL_PRO_PUBLIC_KEY");
const SITE: Option<&str> = option_env!("FOLDERPAL_SITE_URL");
const LICENSE_KEY: &str = "pro-purchase-v2";
// Only an explicitly configured development build accepts test-mode Stripe proofs.
const SANDBOX: bool = cfg!(debug_assertions) && option_env!("FOLDERPAL_STRIPE_TEST").is_some();
const TTL: Duration = Duration::from_secs(3600);

#[derive(Deserialize)]
struct Proof {
    signature: String,
}

#[derive(Serialize)]
pub struct ProStatus {
    active: bool,
    configured: bool,
}

fn site() -> Option<String> {
    let url = reqwest::Url::parse(SITE?).ok()?;
    let allowed = if SANDBOX {
        url.scheme() == "http" && matches!(url.host_str(), Some("localhost" | "127.0.0.1"))
    } else {
        url.scheme() == "https"
    };
    if !allowed
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let public = VerifyingKey::from_bytes(&decode(ISSUER?).ok()?).ok()?;
    if public.is_weak() {
        return None;
    }
    Some(url.origin().ascii_serialization())
}

fn verify(issuer: &str, code: &str, nonce: &str, proof: &Proof) -> Result<()> {
    let key = VerifyingKey::from_bytes(&decode(issuer)?)
        .map_err(|_| Error::msg("Invalid Pro issuer key"))?;
    let signature = Signature::from_bytes(&decode(&proof.signature)?);
    let domain = if SANDBOX {
        "folderpal-pro-test-v2"
    } else {
        "folderpal-pro-v2"
    };
    key.verify_strict(
        format!("{domain}\nusd\n2000\n{code}\n{nonce}").as_bytes(),
        &signature,
    )
    .map_err(|_| Error::msg("Could not verify the purchase"))
}

pub fn require(state: &AppState) -> Result<()> {
    if state
        .pro_until
        .lock()
        .unwrap()
        .is_some_and(|until| Instant::now() < until)
    {
        Ok(())
    } else {
        Err(Error::msg(
            "Activate FolderPal Pro in Settings to use this feature",
        ))
    }
}

async fn validate(state: &AppState, code: &str) -> Result<()> {
    let origin = site().ok_or_else(|| Error::msg("Pro checkout is not configured yet"))?;
    if code.len() != 67
        || !code.starts_with("FP-")
        || !code[3..].bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(Error::msg(
            "Paste the activation code from your completed purchase",
        ));
    }
    let mut challenge = [0; 32];
    getrandom::fill(&mut challenge).map_err(|_| Error::msg("Could not start license check"))?;
    let nonce = hex(&challenge);
    let offline =
        || Error::msg("Unable to confirm your purchase. Check your connection and try again.");
    let result = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| offline())?
        .post(format!("{origin}/api/activate"))
        .json(&serde_json::json!({"code":code,"nonce":nonce}))
        .send()
        .await
        .map_err(|_| offline())?;
    if result.status() == reqwest::StatusCode::FORBIDDEN {
        let conn = state.db();
        if db::get_setting(&conn, LICENSE_KEY)?.as_deref() == Some(code) {
            *state.pro_until.lock().unwrap() = None;
            conn.execute("DELETE FROM settings WHERE key=?", [LICENSE_KEY])?;
        }
        return Err(Error::msg("No active $20 Pro purchase matches this code"));
    }
    if !result.status().is_success() {
        return Err(offline());
    }
    let proof: Proof = result.json().await.map_err(|_| offline())?;
    verify(ISSUER.unwrap(), code, &nonce, &proof)?;
    db::set_setting(&state.db(), LICENSE_KEY, code)?;
    *state.pro_until.lock().unwrap() = Some(Instant::now() + TTL);
    Ok(())
}

#[tauri::command]
pub async fn pro_status(state: State<'_, Shared>) -> Result<ProStatus> {
    let configured = site().is_some();
    let due = state
        .pro_until
        .lock()
        .unwrap()
        .is_none_or(|t| t <= Instant::now() + Duration::from_secs(900));
    if configured && due {
        let stored = db::get_setting(&state.db(), LICENSE_KEY)?;
        if let Some(code) = stored {
            if let Err(err) = validate(&state, &code).await {
                if require(&state).is_err() {
                    return Err(err);
                }
            }
        }
    }
    Ok(ProStatus {
        configured,
        active: require(&state).is_ok(),
    })
}

#[tauri::command]
pub async fn activate_pro(state: State<'_, Shared>, license: String) -> Result<ProStatus> {
    validate(&state, license.trim()).await?;
    Ok(ProStatus {
        configured: true,
        active: true,
    })
}

#[tauri::command]
pub fn buy_pro() -> Result<()> {
    let origin = site().ok_or_else(|| Error::msg("Pro checkout is not configured yet"))?;
    std::process::Command::new("explorer.exe")
        .arg(format!("{origin}/#pricing"))
        .spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    #[test]
    fn proof_requires_correct_issuer_amount_and_fresh_challenge() {
        let key = SigningKey::from_bytes(&[37; 32]);
        let issuer = hex(&key.verifying_key().to_bytes());
        let proof = Proof {
            signature: hex(&key
                .sign(b"folderpal-pro-v2\nusd\n2000\ncode\nfirst")
                .to_bytes()),
        };
        verify(&issuer, "code", "first", &proof).unwrap();
        assert!(verify(&issuer, "other", "first", &proof).is_err());
        assert!(verify(&issuer, "code", "next", &proof).is_err());
        let wrong = Proof {
            signature: hex(&key
                .sign(b"folderpal-pro-v2\nusd\n100\ncode\nfirst")
                .to_bytes()),
        };
        assert!(verify(&issuer, "code", "first", &wrong).is_err());
    }
    #[test]
    fn no_debug_or_database_bypass() {
        let temp = tempfile::tempdir().unwrap();
        let state = crate::integration::fixture(temp.path());
        db::set_setting(&state.db(), LICENSE_KEY, "fake").unwrap();
        assert!(require(&state).is_err());
        *state.pro_until.lock().unwrap() = Some(Instant::now() + TTL);
        assert!(require(&state).is_ok());
        *state.pro_until.lock().unwrap() = Some(Instant::now());
        assert!(require(&state).is_err());
    }
}
