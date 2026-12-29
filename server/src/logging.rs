//! Structured server logging via `tracing` + `tracing-subscriber`.
//!
//! - Production (`LOG_FORMAT=json` or `DEBUG=False`): single-line JSON to stdout with
//!   flattened structured fields for Docker `json-file` / Tencent Cloud CLS ingestion.
//! - Local development (`LOG_FORMAT=pretty` or `DEBUG=True`): human-readable compact logs.
use tracing_subscriber::{EnvFilter, fmt};

pub fn init() {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("murmur_server=info,warn"));
    let debug = std::env::var("DEBUG")
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false);
    let format = std::env::var("LOG_FORMAT")
        .unwrap_or_else(|_| {
            if debug {
                "pretty".into()
            } else {
                "json".into()
            }
        })
        .trim()
        .to_ascii_lowercase();

    if format == "pretty" {
        let _ = fmt()
            .with_env_filter(filter)
            .with_target(true)
            .compact()
            .try_init();
    } else {
        let _ = fmt()
            .with_env_filter(filter)
            .json()
            .flatten_event(true)
            .with_current_span(true)
            .with_span_list(false)
            .try_init();
    }
}
