use serde::Serialize;
use serde_json::{Map, Value};
use tauri::AppHandle;

use crate::remotes::{configured_remote, read_config};
use crate::scans::blocking;
use crate::settings;
use crate::workers::{reach, Unreached};

const CHECK_SIGN_INS: &str = "checkSignIns";
const WITHOUT_SIGN_IN: [&str; 11] = [
    "alias", "cache", "chunker", "combine", "compress", "crypt", "hasher", "local", "memory",
    "press", "union",
];
const OFFLINE: [&str; 17] = [
    "dial tcp",
    "no such host",
    "no route to host",
    "network is unreachable",
    "host is down",
    "name resolution",
    "server misbehaving",
    "connection refused",
    "connection reset",
    "connectex",
    "wsarecv",
    "wsasend",
    "timed out",
    "timeout",
    "deadline exceeded",
    "tls handshake",
    "unexpected eof",
];
const REJECTED: [&str; 29] = [
    "config reconnect",
    "invalid_grant",
    "invalid_client",
    "invalid_token",
    "invalid token",
    "invalid_access_token",
    "expired_access_token",
    "invalidauthenticationtoken",
    "token expired",
    "token has expired",
    "token is expired",
    "expired token",
    "unauthorized",
    "unauthorised",
    "unauthenticated",
    "not authenticated",
    "unable to authenticate",
    "failed to authenticate",
    "authentication failed",
    "authentication required",
    "invalid credentials",
    "invalidaccesskeyid",
    "signaturedoesnotmatch",
    "login failed",
    "login incorrect",
    "wrong password",
    "incorrect password",
    "invalid password",
    "logon is invalid",
];

#[derive(Serialize)]
pub struct Target {
    name: String,
    oauth: bool,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct SignIn {
    state: &'static str,
    message: String,
}

fn uses_browser(settings: &Value) -> bool {
    settings
        .get("token")
        .and_then(Value::as_str)
        .map(str::trim)
        .is_some_and(|token| token.is_empty() || token.starts_with('{'))
}

fn targets(config: Map<String, Value>) -> Vec<Target> {
    config
        .into_iter()
        .filter(|(_, settings)| {
            settings
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|kind| !WITHOUT_SIGN_IN.contains(&kind))
        })
        .map(|(name, settings)| Target {
            oauth: uses_browser(&settings),
            name,
        })
        .collect()
}

fn classify(problem: &str) -> &'static str {
    let text = problem.to_lowercase();
    let mentions = |words: &[&str]| words.iter().any(|word| text.contains(word));
    if mentions(&OFFLINE) {
        "unreachable"
    } else if mentions(&REJECTED) {
        "expired"
    } else {
        "error"
    }
}

fn check(target: &str) -> Result<SignIn, String> {
    let (state, message) = match reach(target) {
        Ok(()) => ("ok", String::new()),
        Err(Unreached::NotStarted(problem)) => return Err(problem),
        Err(Unreached::TimedOut) => ("unreachable", "It took too long to answer.".to_string()),
        Err(Unreached::Failed { problem, .. }) => (classify(&problem), problem),
    };
    Ok(SignIn { state, message })
}

#[tauri::command]
pub fn get_sign_in_check(app: AppHandle) -> bool {
    settings::load(&app, CHECK_SIGN_INS)
        .and_then(|value| value.as_bool())
        .unwrap_or(true)
}

#[tauri::command]
pub fn set_sign_in_check(app: AppHandle, enabled: bool) -> Result<(), String> {
    settings::store(&app, CHECK_SIGN_INS, Value::Bool(enabled))
}

#[tauri::command]
pub async fn list_sign_ins() -> Result<Vec<Target>, String> {
    read_config().await.map(targets)
}

#[tauri::command]
pub async fn check_sign_in(remote: String) -> Result<SignIn, String> {
    let remote = configured_remote(&remote).await?;
    blocking(move || check(&format!("{remote}:"))).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rejected_sign_ins_are_recognised() {
        for problem in [
            "Couldn't find root directory ID: Get \"https://www.googleapis.com/drive/v3/files/root\": couldn't fetch token: invalid_grant: maybe token expired? - try refreshing with \"rclone config reconnect gdrive:\"",
            "Drive: failed when making oauth client: failed to create oauth client: empty token found - please run \"rclone config reconnect gdrive:\"",
            "Couldn't list files: 401 Unauthorized: 401 Unauthorized",
            "Operation error S3: ListBuckets, https response error StatusCode: 403, api error InvalidAccessKeyId: The AWS Access Key Id you provided does not exist in our records.",
            "Failed to authorize account: failed to authenticate: Unknown 401  (401 bad_auth_token)",
        ] {
            assert_eq!(classify(problem), "expired", "{problem}");
        }
    }

    #[test]
    fn being_offline_is_not_an_expired_sign_in() {
        for problem in [
            "Couldn't fetch token: Post \"https://oauth2.googleapis.com/token\": dial tcp: lookup oauth2.googleapis.com: no such host - try refreshing with \"rclone config reconnect gdrive:\"",
            "Couldn't list files: Propfind \"http://127.0.0.1:9/\": dial tcp 127.0.0.1:9: connectex: No connection could be made",
        ] {
            assert_eq!(classify(problem), "unreachable", "{problem}");
        }
    }

    #[test]
    fn a_refused_request_is_not_an_expired_sign_in() {
        for problem in [
            "Operation error S3: ListBuckets, https response error StatusCode: 403, api error AccessDenied: Access Denied",
            "Googleapi: Error 403: User Rate Limit Exceeded, userRateLimitExceeded",
        ] {
            assert_eq!(classify(problem), "error", "{problem}");
        }
    }

    #[test]
    fn only_remotes_with_a_sign_in_are_checked() {
        let config = json!({
            "box": { "type": "box", "token": "{\"access_token\":\"x\"}" },
            "disk": { "type": "local" },
            "drive": { "type": "drive", "token": "" },
            "links": { "type": "linkbox", "token": "abc" },
            "nas": { "type": "sftp" },
            "odd": {},
            "vault": { "type": "crypt" }
        });
        let found: Vec<(String, bool)> = targets(config.as_object().unwrap().clone())
            .into_iter()
            .map(|target| (target.name, target.oauth))
            .collect();
        let expected = [
            ("box", true),
            ("drive", true),
            ("links", false),
            ("nas", false),
        ];
        assert_eq!(
            found,
            expected.map(|(name, oauth)| (name.to_string(), oauth))
        );
    }
}
