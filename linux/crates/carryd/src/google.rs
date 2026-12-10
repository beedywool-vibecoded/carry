//! The Google OAuth client of this build: `CARRY_GOOGLE_CLIENT_ID` / `CARRY_GOOGLE_CLIENT_SECRET`
//! at build time, or `~/.config/carry/google.json` (wins when present), in Carry's shape
//! `{"clientId","clientSecret"}` or as Google Cloud's downloaded `{"installed":{…}}`.

use carry_core::{Error, Result};
use carry_storage::OAuthClient;
use std::path::Path;

pub fn client(config_dir: &Path) -> Result<OAuthClient> {
    if let Ok(text) = std::fs::read_to_string(config_dir.join("carry/google.json"))
        && let Ok(v) = serde_json::from_str::<serde_json::Value>(&text)
    {
        let pick = |a: &str, b: &str| {
            v[a].as_str()
                .or_else(|| v["installed"][b].as_str())
                .map(String::from)
        };
        if let (Some(id), Some(secret)) = (
            pick("clientId", "client_id"),
            pick("clientSecret", "client_secret"),
        ) {
            return Ok(OAuthClient {
                client_id: id,
                client_secret: secret,
            });
        }
    }
    match (
        option_env!("CARRY_GOOGLE_CLIENT_ID"),
        option_env!("CARRY_GOOGLE_CLIENT_SECRET"),
    ) {
        (Some(id), Some(secret)) if !id.is_empty() => Ok(OAuthClient {
            client_id: id.into(),
            client_secret: secret.into(),
        }),
        _ => Err(Error::io("Google Drive isn't set up in this build.")),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_both_shapes() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("carry")).unwrap();
        let f = dir.path().join("carry/google.json");
        std::fs::write(&f, r#"{"installed":{"client_id":"a","client_secret":"b"}}"#).unwrap();
        assert_eq!(super::client(dir.path()).unwrap().client_id, "a");
        std::fs::write(&f, r#"{"clientId":"c","clientSecret":"d"}"#).unwrap();
        assert_eq!(super::client(dir.path()).unwrap().client_secret, "d");
    }
}
