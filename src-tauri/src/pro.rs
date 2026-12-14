use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::db;
use crate::error::{Error, Result};
use crate::report::decode;
use crate::state::{AppState, Shared};

const ISSUER_KEY: Option<&str> = option_env!("FOLDERPAL_PRO_PUBLIC_KEY");
const LICENSE_KEY: &str = "pro-license-v1";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct License {
    license_id: String,
    signature: String,
}

#[derive(Serialize)]
pub struct ProStatus {
    active: bool,
    configured: bool,
}

fn verify(issuer: &str, text: &str) -> Result<()> {
    if text.len() > 4096 {
        return Err(Error::msg("Pro license exceeds the maximum length"));
    }
    let license: License = serde_json::from_str(text)?;
    let id = license.license_id.as_bytes();
    if id.is_empty()
        || id.len() > 100
        || !id.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'-')
    {
        return Err(Error::msg("Invalid FolderPal Pro license ID"));
    }
    let key = VerifyingKey::from_bytes(&decode(issuer)?)
        .map_err(|_| Error::msg("Invalid Pro issuer key"))?;
    let signature = Signature::from_bytes(&decode(&license.signature)?);
    key.verify_strict(
        format!("folderpal-pro-v1\n{}", license.license_id).as_bytes(),
        &signature,
    )
    .map_err(|_| Error::msg("Invalid FolderPal Pro signature"))
}

fn status(state: &AppState) -> Result<ProStatus> {
    let active = match ISSUER_KEY {
        Some(issuer) => db::get_setting(&state.db(), LICENSE_KEY)?
            .is_some_and(|license| verify(issuer, &license).is_ok()),
        None => cfg!(debug_assertions),
    };
    Ok(ProStatus {
        active,
        configured: ISSUER_KEY.is_some(),
    })
}

pub fn require(state: &AppState) -> Result<()> {
    if status(state)?.active {
        Ok(())
    } else {
        Err(Error::msg("This feature requires FolderPal Pro"))
    }
}

#[tauri::command(async)]
pub fn pro_status(state: State<'_, Shared>) -> Result<ProStatus> {
    status(&state)
}

#[tauri::command(async)]
pub fn activate_pro(state: State<'_, Shared>, license: String) -> Result<ProStatus> {
    let issuer = ISSUER_KEY.ok_or_else(|| Error::msg("This build has no Pro issuer key"))?;
    verify(issuer, &license)?;
    db::set_setting(&state.db(), LICENSE_KEY, &license)?;
    status(&state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::hex;
    use ed25519_dalek::{Signer, SigningKey};

    #[test]
    fn accepts_only_licenses_signed_by_the_issuer() {
        let key = SigningKey::from_bytes(&[37; 32]);
        let issuer = hex(&key.verifying_key().to_bytes());
        let signature = hex(&key.sign(b"folderpal-pro-v1\nexample-001").to_bytes());
        let license =
            serde_json::json!({ "licenseId": "example-001", "signature": signature }).to_string();
        assert!(verify(&issuer, &license).is_ok());
        assert!(verify(&issuer, &license.replace("001", "002")).is_err());
        let another_issuer = hex(&SigningKey::from_bytes(&[99; 32]).verifying_key().to_bytes());
        assert!(verify(&another_issuer, &license).is_err());
    }
}
