use anyhow::{Context, Result, ensure};
use axum_server::tls_rustls::RustlsConfig;
use clap::{Parser, Subcommand};
use locus::{api, store::Store};
use rand::{RngCore, rngs::OsRng};
use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    net::SocketAddr,
    path::{Path, PathBuf},
};
use time::{Duration, OffsetDateTime};
use url::Url;

#[derive(Parser)]
#[command(version, about = "Locus personal context server")]
struct Args {
    #[arg(long, global = true, env = "LOCUS_CONFIG", default_value = ".locus")]
    config: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create encryption material, a localhost certificate and one owner token
    Init,
    /// Replace the owner token, effective on restart. Keep the printed token safe
    RotateOwner,
    /// Generate a fresh localhost TLS certificate and CA. Restart and trust the new CA
    RenewLocalTls,
    /// Serve hosted accounts behind a trusted HTTPS reverse proxy
    Hosted {
        #[arg(long, env = "LOCUS_BIND", default_value = "127.0.0.1:8080")]
        bind: SocketAddr,
        #[arg(long, env = "LOCUS_URL")]
        origin: String,
    },
    /// Serve the dashboard, REST API and MCP over HTTPS
    Serve {
        #[arg(long, env = "LOCUS_BIND", default_value = "127.0.0.1:8443")]
        bind: SocketAddr,
        #[arg(long, env = "LOCUS_URL", default_value = "https://localhost:8443")]
        origin: String,
        #[arg(long, env = "LOCUS_DATABASE")]
        database: Option<PathBuf>,
        #[arg(long, env = "LOCUS_TLS_CERT")]
        cert: Option<PathBuf>,
        #[arg(long, env = "LOCUS_TLS_KEY")]
        key: Option<PathBuf>,
    },
}

fn random_hex() -> String {
    let mut bytes = [0; 32];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

fn write_private(path: &Path, value: &str) -> Result<()> {
    let mut opts = fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let tmp = path.with_extension(format!("new-{}", random_hex()));
    let mut file = opts.write(true).create_new(true).open(&tmp)?;
    file.write_all(value.as_bytes())?;
    file.sync_all()?;
    fs::rename(tmp, path)?;
    Ok(())
}

fn read_hex(path: &Path) -> Result<[u8; 32]> {
    let data = fs::read_to_string(path).with_context(|| {
        format!(
            "Could not read {}. Run locusd init for a new installation.",
            path.display()
        )
    })?;
    let mut bytes = [0; 32];
    hex::decode_to_slice(data.trim(), &mut bytes).context("Expected a 32-byte hex key")?;
    Ok(bytes)
}

fn owner_token(config: &Path) -> Result<()> {
    let token = format!("lc_owner_{}", random_hex());
    write_private(
        &config.join("owner.sha256"),
        &hex::encode(Sha256::digest(&token)),
    )?;
    eprintln!("Save this owner token in your password manager. It will only be shown once.");
    println!("{token}");
    Ok(())
}

fn local_tls(config: &Path) -> Result<()> {
    let mut ca = CertificateParams::new(vec![])?;
    ca.distinguished_name
        .push(DnType::CommonName, "Locus local CA");
    ca.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    ca.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    let now = OffsetDateTime::now_utc();
    ca.not_before = now - Duration::days(1);
    ca.not_after = now + Duration::days(3650);
    // The CA private key is discarded. It cannot issue further certificates.
    let signer = KeyPair::generate()?;
    let root = ca.self_signed(&signer)?;
    let issuer = Issuer::new(ca, signer);
    let mut leaf =
        CertificateParams::new(vec!["localhost".into(), "127.0.0.1".into(), "::1".into()])?;
    leaf.distinguished_name
        .push(DnType::CommonName, "localhost");
    leaf.extended_key_usages
        .push(ExtendedKeyUsagePurpose::ServerAuth);
    leaf.not_before = now - Duration::days(1);
    leaf.not_after = now + Duration::days(365);
    let key = KeyPair::generate()?;
    let cert = leaf.signed_by(&key, &issuer)?;
    write_private(&config.join("tls.key"), &key.serialize_pem())?;
    write_private(&config.join("tls.pem"), &cert.pem())?;
    write_private(&config.join("localhost-ca.pem"), &root.pem())?;
    eprintln!(
        "Local CA certificate written to {}",
        config.join("localhost-ca.pem").display()
    );
    Ok(())
}

fn initialize(config: &Path) -> Result<()> {
    let mut dir = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        dir.mode(0o700);
    }
    dir.recursive(true).create(config)?;
    ensure!(
        fs::read_dir(config)?.next().is_none(),
        "Initialization requires an empty config directory"
    );
    // Claim initialization exclusively before writing any secret.
    let lock = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(config.join(".initialized"))?;
    lock.sync_all()?;
    write_private(&config.join("master.key"), &random_hex())?;
    local_tls(config)?;
    owner_token(config)
}

#[tokio::main]
async fn main() -> Result<()> {
    let Args { config, command } = Args::parse();
    match command {
        Command::Hosted { bind, origin } => {
            let app = locus::hosted::router(&origin).await?;
            let listener = tokio::net::TcpListener::bind(bind).await?;
            eprintln!("Locus hosted service listening on {bind}");
            axum::serve(listener, app).await?;
            Ok(())
        }
        Command::Init => initialize(&config),
        Command::RotateOwner => {
            read_hex(&config.join("owner.sha256"))?;
            owner_token(&config)
        }
        Command::RenewLocalTls => {
            read_hex(&config.join("master.key"))?;
            local_tls(&config)
        }
        Command::Serve {
            bind,
            origin,
            database,
            cert,
            key,
        } => {
            let url = Url::parse(&origin)?;
            ensure!(
                url.scheme() == "https"
                    && url.origin().ascii_serialization() == origin.trim_end_matches('/'),
                "LOCUS_URL must be an HTTPS origin with no path, credentials, query or fragment"
            );
            ensure!(
                cert.is_some() == key.is_some(),
                "Specify both TLS certificate and key paths"
            );
            let tls = RustlsConfig::from_pem_file(
                cert.unwrap_or_else(|| config.join("tls.pem")),
                key.unwrap_or_else(|| config.join("tls.key")),
            )
            .await
            .context("Cannot load TLS files. Initialize a new deployment with locusd init.")?;
            let owner = read_hex(&config.join("owner.sha256"))?;
            let db = database.unwrap_or_else(|| config.join("locus.db"));
            let store = Store::open(&db, &read_hex(&config.join("master.key"))?)
                .context("Cannot open the encrypted database")?;
            let app = api::router(store, owner, url.origin().ascii_serialization());
            eprintln!("Locus serving {origin} on {bind}");
            axum_server::bind_rustls(bind, tls)
                .serve(app.into_make_service())
                .await?;
            Ok(())
        }
    }
}
