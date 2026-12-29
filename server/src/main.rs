fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".env");
    if path.is_file() {
        dotenvy::from_path(path)?;
    } else {
        dotenvy::dotenv().ok();
    }
    murmur_server::init_logging();
    let runtime = tokio::runtime::Runtime::new()?;
    match std::env::args().nth(1).as_deref() {
        None => runtime.block_on(murmur_server::run()),
        Some("--check-emblem") => runtime.block_on(murmur_server::check_emblem()),
        Some(_) => Err("usage: murmur-server [--check-emblem]".into()),
    }
}
