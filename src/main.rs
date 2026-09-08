mod store;

use std::net::SocketAddr;
use std::path::PathBuf;

use clap::Parser;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as ConnBuilder;
use hyper_util::service::TowerToHyperService;
use s3s::auth::SimpleAuth;
use s3s::service::S3ServiceBuilder;
use tokio::net::TcpListener;
use tracing::info;

use crate::store::FileStore;

#[derive(Parser, Debug)]
#[command(name = "s3box", about = "Lightweight S3-compatible object store on a local directory")]
struct Args {
    /// Listen address
    #[arg(long, default_value = "0.0.0.0:9000", env = "S3BOX_BIND")]
    bind: SocketAddr,

    /// Data directory (one subdirectory per bucket)
    #[arg(long, default_value = "./data", env = "S3BOX_DATA_DIR")]
    data_dir: PathBuf,

    #[arg(long, default_value = "s3box", env = "S3BOX_ACCESS_KEY")]
    access_key: String,

    #[arg(long, default_value = "s3boxsecret", env = "S3BOX_SECRET_KEY")]
    secret_key: String,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let args = Args::parse();
    std::fs::create_dir_all(&args.data_dir)?;

    let store = FileStore::new(&args.data_dir);
    let mut builder = S3ServiceBuilder::new(store);
    builder.set_auth(SimpleAuth::from_single(args.access_key.clone(), args.secret_key.clone()));
    let service = builder.build();

    let listener = TcpListener::bind(args.bind).await?;
    info!(
        bind = %args.bind,
        data_dir = %args.data_dir.display(),
        "s3box listening (path-style S3; SigV4 + presign via s3s)"
    );

    loop {
        let (stream, peer) = listener.accept().await?;
        let service = service.clone();
        tokio::spawn(async move {
            let io = TokioIo::new(stream);
            if let Err(err) = ConnBuilder::new(TokioExecutor::new())
                .serve_connection(io, TowerToHyperService::new(service))
                .await
            {
                tracing::debug!(%peer, %err, "connection closed");
            }
        });
    }
}
