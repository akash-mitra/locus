mod google;
pub(crate) mod storage;

use anyhow::{Context, Result, ensure};
use std::env;
use url::Url;

pub async fn router(origin: &str) -> Result<axum::Router> {
    let url = Url::parse(origin)?;
    ensure!(
        url.scheme() == "https"
            && url.origin().ascii_serialization() == origin.trim_end_matches('/'),
        "LOCUS_URL must be an HTTPS origin"
    );
    let origin = url.origin().ascii_serialization();
    let google = google::Google::new(&origin)?;
    let storage = tokio::task::spawn_blocking(|| {
        let mut key = [0; 32];
        hex::decode_to_slice(env::var("LOCUS_MASTER_KEY")?, &mut key)
            .context("LOCUS_MASTER_KEY must be a 32-byte hex key")?;
        let database = env::var("LOCUS_DATABASE_URL")?;
        storage::Storage::new(&database, key).context("Cannot initialize hosted storage")
    })
    .await??;
    let auth = google::routes(google, storage.clone());
    Ok(crate::api::hosted_router(storage, origin, auth))
}
