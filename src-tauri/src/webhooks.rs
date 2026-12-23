use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::AppHandle;

use crate::history::RunRecord;
use crate::settings;

const KEY: &str = "webhooks";
const MAX_URL_LENGTH: usize = 2000;
const MAX_MESSAGE_LENGTH: usize = 500;
const MAX_FIELD_LENGTH: usize = 1000;
const FORMATS: [&str; 3] = ["json", "discord", "slack"];
const SUCCEEDED: &str = "job.succeeded";
const FAILED: &str = "job.failed";
const URL_ERROR: &str = "Enter a full http:// or https:// address.";
const DISCORD_SUCCESS_COLOR: u32 = 0x2e_cc71;
const DISCORD_FAILURE_COLOR: u32 = 0xe7_4c3c;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Target {
    enabled: bool,
    url: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Webhooks {
    on_success: Target,
    on_failure: Target,
    format: String,
}

impl Default for Webhooks {
    fn default() -> Self {
        Self {
            on_success: Target::default(),
            on_failure: Target::default(),
            format: "json".to_string(),
        }
    }
}

impl Webhooks {
    fn normalized(mut self) -> Self {
        for target in [&mut self.on_success, &mut self.on_failure] {
            target.url = target.url.trim().chars().take(MAX_URL_LENGTH).collect();
        }
        if !FORMATS.contains(&self.format.as_str()) {
            self.format = "json".to_string();
        }
        self
    }

    fn target(&self, event: &str) -> &Target {
        if event == SUCCEEDED {
            &self.on_success
        } else {
            &self.on_failure
        }
    }
}

#[derive(Serialize)]
pub struct TestResult {
    ok: bool,
    status: u16,
}

struct Details {
    name: Option<String>,
    operation: String,
    source: String,
    destination: String,
    scheduled: bool,
    started_at: u64,
    finished_at: u64,
    message: String,
    transferred: Option<String>,
    total: Option<String>,
    files: Option<u64>,
    errors: u64,
}

impl From<&RunRecord> for Details {
    fn from(run: &RunRecord) -> Self {
        Self {
            name: run.name.clone().filter(|name| !name.trim().is_empty()),
            operation: run.operation.clone(),
            source: run.source.clone(),
            destination: run.destination.clone(),
            scheduled: run.scheduled,
            started_at: run.started_at,
            finished_at: run.finished_at,
            message: run.message.clone(),
            transferred: run.transferred.clone(),
            total: run.total.clone(),
            files: run.files,
            errors: run.errors,
        }
    }
}

fn is_valid_url(url: &str) -> bool {
    let Ok(uri) = url.parse::<ureq::http::Uri>() else {
        return false;
    };
    matches!(uri.scheme_str(), Some("http" | "https"))
        && uri.host().is_some_and(|host| !host.is_empty())
}

fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let mut short: String = text.chars().take(limit - 1).collect();
    short.push('…');
    short
}

fn duration_text(seconds: u64) -> String {
    let (hours, minutes, rest) = (seconds / 3600, (seconds % 3600) / 60, seconds % 60);
    if hours > 0 {
        format!("{hours}h {minutes}m {rest}s")
    } else if minutes > 0 {
        format!("{minutes}m {rest}s")
    } else {
        format!("{rest}s")
    }
}

fn iso_time(millis: u64) -> String {
    let seconds = millis / 1000;
    let days = (seconds / 86_400) as i64;
    let rest = seconds % 86_400;
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        (rest % 3600) / 60,
        rest % 60
    )
}

fn code(text: &str) -> String {
    format!("`{}`", truncate(&text.replace('`', "'"), MAX_FIELD_LENGTH))
}

fn stats_fields(details: &Details) -> Vec<Value> {
    let mut fields = Vec::new();
    if let Some(transferred) = &details.transferred {
        let value = match &details.total {
            Some(total) => format!("{transferred} / {total}"),
            None => transferred.clone(),
        };
        fields.push(json!({ "name": "Transferred", "value": value, "inline": true }));
    }
    if let Some(files) = details.files {
        fields.push(json!({ "name": "Files", "value": files.to_string(), "inline": true }));
    }
    if details.errors > 0 {
        fields
            .push(json!({ "name": "Errors", "value": details.errors.to_string(), "inline": true }));
    }
    fields
}

fn payload(event: &str, details: &Details, format: &str) -> Value {
    let succeeded = event == SUCCEEDED;
    let seconds = details.finished_at.saturating_sub(details.started_at) / 1000;
    let label = details
        .name
        .as_ref()
        .map(|name| format!("\"{name}\""))
        .unwrap_or_else(|| "Job".to_string());
    let route = format!(
        "{} {} → {}",
        details.operation, details.source, details.destination
    );
    match format {
        "discord" => {
            let mut fields = vec![
                json!({ "name": "Operation", "value": details.operation, "inline": true }),
                json!({ "name": "Duration", "value": duration_text(seconds), "inline": true }),
                json!({ "name": "Trigger", "value": if details.scheduled { "Scheduled" } else { "Manual" }, "inline": true }),
                json!({ "name": "Source", "value": code(&details.source) }),
                json!({ "name": "Destination", "value": code(&details.destination) }),
            ];
            fields.extend(stats_fields(details));
            let mut embed = json!({
                "title": if succeeded { format!("✅ {label} finished") } else { format!("❌ {label} failed") },
                "color": if succeeded { DISCORD_SUCCESS_COLOR } else { DISCORD_FAILURE_COLOR },
                "fields": fields,
                "footer": { "text": "Glasswing" },
                "timestamp": iso_time(details.finished_at),
            });
            if !succeeded && !details.message.is_empty() {
                let message = truncate(&details.message.replace("```", "'''"), MAX_MESSAGE_LENGTH);
                embed["description"] = Value::String(format!("```\n{message}\n```"));
            }
            json!({ "username": "Glasswing", "embeds": [embed] })
        }
        "slack" => {
            let text = if succeeded {
                format!("✅ {label} finished: {route} ({})", duration_text(seconds))
            } else {
                let reason = if details.message.is_empty() {
                    &route
                } else {
                    &details.message
                };
                format!(
                    "❌ {label} failed: {}",
                    truncate(reason, MAX_MESSAGE_LENGTH)
                )
            };
            json!({ "text": text })
        }
        _ => {
            let mut body = json!({
                "event": event,
                "app": "Glasswing",
                "job": {
                    "name": details.name,
                    "operation": details.operation,
                    "source": details.source,
                    "destination": details.destination,
                    "scheduled": details.scheduled,
                },
                "startedAt": iso_time(details.started_at),
                "finishedAt": iso_time(details.finished_at),
                "durationSeconds": seconds,
                "message": details.message,
            });
            if details.transferred.is_some() || details.files.is_some() || details.errors > 0 {
                body["stats"] = json!({
                    "transferred": details.transferred,
                    "total": details.total,
                    "files": details.files,
                    "errors": details.errors,
                });
            }
            body
        }
    }
}

fn sample(event: &str) -> Details {
    let finished_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|time| time.as_millis() as u64)
        .unwrap_or_default();
    let failed = event == FAILED;
    Details {
        name: Some("Test webhook".to_string()),
        operation: "sync".to_string(),
        source: "gdrive:photos".to_string(),
        destination: "/backup".to_string(),
        scheduled: false,
        started_at: finished_at.saturating_sub(192_000),
        finished_at,
        message: if failed {
            "Couldn't reach the destination."
        } else {
            "Job completed successfully."
        }
        .to_string(),
        transferred: Some("1.2 GiB".to_string()),
        total: Some("1.2 GiB".to_string()),
        files: Some(42),
        errors: u64::from(failed),
    }
}

fn send(url: &str, body: &Value) -> Result<u16, String> {
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .user_agent("Glasswing")
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(10)))
        .build()
        .into();
    let response = agent
        .post(url)
        .header("Content-Type", "application/json")
        .send(body.to_string())
        .map_err(|error| match error {
            ureq::Error::Timeout(_) => "The request timed out.".to_string(),
            other => other.to_string(),
        })?;
    Ok(response.status().as_u16())
}

fn load(app: &AppHandle) -> Webhooks {
    settings::load(app, KEY)
        .and_then(|value| serde_json::from_value::<Webhooks>(value).ok())
        .unwrap_or_default()
        .normalized()
}

#[tauri::command]
pub fn get_webhooks(app: AppHandle) -> Webhooks {
    load(&app)
}

#[tauri::command]
pub fn set_webhooks(app: AppHandle, value: Webhooks) -> Result<Webhooks, String> {
    let value = value.normalized();
    for (label, target) in [
        ("When a job finishes", &value.on_success),
        ("When a job fails", &value.on_failure),
    ] {
        if target.enabled && !is_valid_url(&target.url) {
            return Err(format!("{label}: {}", URL_ERROR.to_lowercase()));
        }
    }
    let stored = serde_json::to_value(&value).map_err(|error| error.to_string())?;
    settings::store(&app, KEY, stored)?;
    Ok(value)
}

#[tauri::command]
pub async fn test_webhook(
    event: String,
    url: String,
    format: String,
) -> Result<TestResult, String> {
    if event != SUCCEEDED && event != FAILED {
        return Err("Unknown event.".to_string());
    }
    let url = url.trim().to_string();
    if !is_valid_url(&url) {
        return Err(URL_ERROR.to_string());
    }
    let format = if FORMATS.contains(&format.as_str()) {
        format
    } else {
        "json".to_string()
    };
    let body = payload(&event, &sample(&event), &format);
    let status = tauri::async_runtime::spawn_blocking(move || send(&url, &body))
        .await
        .map_err(|error| error.to_string())??;
    Ok(TestResult {
        ok: (200..300).contains(&status),
        status,
    })
}

pub fn job_finished(app: &AppHandle, run: &RunRecord, success: bool) {
    let config = load(app);
    let event = if success { SUCCEEDED } else { FAILED };
    let target = config.target(event);
    if !target.enabled || !is_valid_url(&target.url) {
        return;
    }
    let url = target.url.clone();
    let body = payload(event, &Details::from(run), &config.format);
    std::thread::spawn(move || {
        let _ = send(&url, &body);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn details() -> Details {
        Details {
            name: Some("Photos".to_string()),
            operation: "sync".to_string(),
            source: "gdrive:photos".to_string(),
            destination: "/backup".to_string(),
            scheduled: false,
            started_at: 1_766_000_000_000,
            finished_at: 1_766_000_125_000,
            message: "Something `broke`".to_string(),
            transferred: Some("1 GiB".to_string()),
            total: Some("2 GiB".to_string()),
            files: Some(3),
            errors: 1,
        }
    }

    #[test]
    fn only_web_addresses_are_accepted() {
        for url in ["https://example.com/hook", "http://192.168.1.5:8080/x"] {
            assert!(is_valid_url(url), "{url}");
        }
        for url in [
            "",
            "example.com",
            "ftp://example.com",
            "file:///c:/x",
            "https://",
        ] {
            assert!(!is_valid_url(url), "{url}");
        }
    }

    #[test]
    fn times_are_written_in_utc() {
        assert_eq!(iso_time(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_time(951_782_400_000), "2000-02-29T00:00:00Z");
        assert_eq!(iso_time(1_766_000_125_000), "2025-12-17T19:35:25Z");
    }

    #[test]
    fn each_format_says_what_happened() {
        let job = details();
        let plain = payload(FAILED, &job, "json");
        assert_eq!(plain["event"], FAILED);
        assert_eq!(plain["durationSeconds"], 125);
        assert_eq!(plain["stats"]["files"], 3);
        let slack = payload(SUCCEEDED, &job, "slack");
        assert_eq!(
            slack["text"],
            "✅ \"Photos\" finished: sync gdrive:photos → /backup (2m 5s)"
        );
        let discord = payload(FAILED, &job, "discord");
        assert_eq!(discord["embeds"][0]["title"], "❌ \"Photos\" failed");
        assert_eq!(discord["embeds"][0]["color"], DISCORD_FAILURE_COLOR);
        assert!(discord["embeds"][0]["description"]
            .as_str()
            .unwrap()
            .contains("Something `broke`"));
    }

    #[test]
    fn settings_are_cleaned_up() {
        let messy = Webhooks {
            on_success: Target {
                enabled: true,
                url: "  https://example.com  ".to_string(),
            },
            on_failure: Target::default(),
            format: "teams".to_string(),
        }
        .normalized();
        assert_eq!(messy.on_success.url, "https://example.com");
        assert_eq!(messy.format, "json");
    }
}
