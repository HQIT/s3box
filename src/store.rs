use std::path::{Path, PathBuf};
use std::time::SystemTime;

use async_trait::async_trait;
use bytes::Bytes;
use futures::TryStreamExt;
use md5::{Digest, Md5};
use s3s::dto::*;
use s3s::{s3_error, S3, S3Request, S3Response, S3Result};
use tokio::fs;
use tokio::io::AsyncWriteExt;

#[derive(Clone)]
pub struct FileStore {
    root: PathBuf,
}

impl FileStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn bucket_dir(&self, bucket: &str) -> S3Result<PathBuf> {
        validate_name(bucket)?;
        Ok(self.root.join(bucket))
    }

    fn object_path(&self, bucket: &str, key: &str) -> S3Result<PathBuf> {
        let dir = self.bucket_dir(bucket)?;
        let mut path = dir;
        for part in key.split('/') {
            if part.is_empty() {
                continue;
            }
            if part == "." || part == ".." || part.contains('\0') {
                return Err(s3_error!(InvalidArgument, "invalid object key"));
            }
            path.push(part);
        }
        if !path.starts_with(&self.root) {
            return Err(s3_error!(InvalidArgument, "invalid object key"));
        }
        Ok(path)
    }
}

fn validate_name(name: &str) -> S3Result<()> {
    if name.is_empty() || name.contains('/') || name.contains('\0') || name == "." || name == ".." {
        return Err(s3_error!(InvalidBucketName, "invalid bucket name"));
    }
    Ok(())
}

fn etag_of(bytes: &[u8]) -> ETag {
    ETag::Strong(format!("{:x}", Md5::digest(bytes)))
}

fn ts(time: SystemTime) -> Timestamp {
    Timestamp::from(time)
}

async fn collect_body(body: StreamingBlob) -> S3Result<Bytes> {
    let chunks: Vec<Bytes> = body
        .try_collect()
        .await
        .map_err(|_| s3_error!(InternalError, "failed to read body"))?;
    Ok(Bytes::from(chunks.concat()))
}

#[async_trait]
impl S3 for FileStore {
    async fn list_buckets(&self, _req: S3Request<ListBucketsInput>) -> S3Result<S3Response<ListBucketsOutput>> {
        let mut buckets = Vec::new();
        let mut entries = fs::read_dir(&self.root)
            .await
            .map_err(|_| s3_error!(InternalError, "cannot read data dir"))?;
        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|_| s3_error!(InternalError, "cannot read data dir"))?
        {
            let meta = entry
                .metadata()
                .await
                .map_err(|_| s3_error!(InternalError, "cannot stat"))?;
            if meta.is_dir() {
                buckets.push(Bucket {
                    name: Some(entry.file_name().to_string_lossy().into_owned()),
                    creation_date: meta.created().ok().or_else(|| meta.modified().ok()).map(ts),
                    ..Default::default()
                });
            }
        }
        Ok(S3Response::new(ListBucketsOutput {
            buckets: Some(buckets),
            ..Default::default()
        }))
    }

    async fn create_bucket(&self, req: S3Request<CreateBucketInput>) -> S3Result<S3Response<CreateBucketOutput>> {
        let dir = self.bucket_dir(&req.input.bucket)?;
        if dir.exists() {
            return Err(s3_error!(BucketAlreadyOwnedByYou, "bucket exists"));
        }
        fs::create_dir_all(&dir)
            .await
            .map_err(|_| s3_error!(InternalError, "cannot create bucket"))?;
        Ok(S3Response::new(CreateBucketOutput {
            location: Some(format!("/{}", req.input.bucket)),
            ..Default::default()
        }))
    }

    async fn head_bucket(&self, req: S3Request<HeadBucketInput>) -> S3Result<S3Response<HeadBucketOutput>> {
        let dir = self.bucket_dir(&req.input.bucket)?;
        if !dir.is_dir() {
            return Err(s3_error!(NoSuchBucket, "bucket does not exist"));
        }
        Ok(S3Response::new(HeadBucketOutput::default()))
    }

    async fn get_bucket_location(
        &self,
        req: S3Request<GetBucketLocationInput>,
    ) -> S3Result<S3Response<GetBucketLocationOutput>> {
        let dir = self.bucket_dir(&req.input.bucket)?;
        if !dir.is_dir() {
            return Err(s3_error!(NoSuchBucket, "bucket does not exist"));
        }
        Ok(S3Response::new(GetBucketLocationOutput {
            location_constraint: None,
        }))
    }

    async fn put_object(&self, req: S3Request<PutObjectInput>) -> S3Result<S3Response<PutObjectOutput>> {
        let input = req.input;
        let path = self.object_path(&input.bucket, &input.key)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .await
                .map_err(|_| s3_error!(InternalError, "cannot create prefix"))?;
        }
        let body = match input.body {
            Some(blob) => collect_body(blob).await?,
            None => Bytes::new(),
        };
        let file_name = path.file_name().and_then(|name| name.to_str()).unwrap_or("object");
        let tmp = path.with_file_name(format!(".{file_name}.tmp"));
        let write_tmp = async {
            let mut file = fs::File::create(&tmp).await?;
            file.write_all(&body).await?;
            file.sync_all().await?;
            fs::rename(&tmp, &path).await?;
            Ok::<(), std::io::Error>(())
        };
        if let Err(_err) = write_tmp.await {
            let _ = std::fs::remove_file(&tmp);
            return Err(s3_error!(InternalError, "cannot write object"));
        }
        Ok(S3Response::new(PutObjectOutput {
            e_tag: Some(etag_of(&body)),
            ..Default::default()
        }))
    }

    async fn get_object(&self, req: S3Request<GetObjectInput>) -> S3Result<S3Response<GetObjectOutput>> {
        let path = self.object_path(&req.input.bucket, &req.input.key)?;
        let bytes = fs::read(&path).await.map_err(|_| s3_error!(NoSuchKey, "object not found"))?;
        let meta = fs::metadata(&path)
            .await
            .map_err(|_| s3_error!(NoSuchKey, "object not found"))?;
        Ok(S3Response::new(GetObjectOutput {
            body: Some(StreamingBlob::from_bytes(Bytes::from(bytes.clone()))),
            content_length: Some(i64::try_from(bytes.len()).unwrap_or(i64::MAX)),
            e_tag: Some(etag_of(&bytes)),
            last_modified: meta.modified().ok().map(ts),
            ..Default::default()
        }))
    }

    async fn head_object(&self, req: S3Request<HeadObjectInput>) -> S3Result<S3Response<HeadObjectOutput>> {
        let path = self.object_path(&req.input.bucket, &req.input.key)?;
        let meta = fs::metadata(&path)
            .await
            .map_err(|_| s3_error!(NoSuchKey, "object not found"))?;
        let bytes = fs::read(&path).await.map_err(|_| s3_error!(NoSuchKey, "object not found"))?;
        Ok(S3Response::new(HeadObjectOutput {
            content_length: Some(i64::try_from(meta.len()).unwrap_or(i64::MAX)),
            e_tag: Some(etag_of(&bytes)),
            last_modified: meta.modified().ok().map(ts),
            ..Default::default()
        }))
    }

    async fn delete_object(&self, req: S3Request<DeleteObjectInput>) -> S3Result<S3Response<DeleteObjectOutput>> {
        let path = self.object_path(&req.input.bucket, &req.input.key)?;
        match fs::remove_file(&path).await {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(s3_error!(InternalError, "cannot delete object")),
        }
        Ok(S3Response::new(DeleteObjectOutput::default()))
    }

    async fn list_objects(&self, req: S3Request<ListObjectsInput>) -> S3Result<S3Response<ListObjectsOutput>> {
        let listed = self
            .list_prefix(&req.input.bucket, req.input.prefix.as_deref(), req.input.max_keys)
            .await?;
        Ok(S3Response::new(ListObjectsOutput {
            name: Some(req.input.bucket),
            prefix: req.input.prefix,
            max_keys: Some(listed.max_keys),
            is_truncated: Some(listed.truncated),
            contents: Some(listed.contents),
            ..Default::default()
        }))
    }

    async fn list_objects_v2(&self, req: S3Request<ListObjectsV2Input>) -> S3Result<S3Response<ListObjectsV2Output>> {
        let listed = self
            .list_prefix(&req.input.bucket, req.input.prefix.as_deref(), req.input.max_keys)
            .await?;
        Ok(S3Response::new(ListObjectsV2Output {
            name: Some(req.input.bucket),
            prefix: req.input.prefix,
            max_keys: Some(listed.max_keys),
            key_count: Some(listed.contents.len() as i32),
            is_truncated: Some(listed.truncated),
            contents: Some(listed.contents),
            ..Default::default()
        }))
    }
}

struct Listed {
    contents: Vec<Object>,
    truncated: bool,
    max_keys: i32,
}

impl FileStore {
    async fn list_prefix(&self, bucket: &str, prefix: Option<&str>, max_keys: Option<i32>) -> S3Result<Listed> {
        let dir = self.bucket_dir(bucket)?;
        if !dir.is_dir() {
            return Err(s3_error!(NoSuchBucket, "bucket does not exist"));
        }
        let prefix = prefix.unwrap_or("");
        let max_keys = max_keys.unwrap_or(1000).clamp(1, 1000) as usize;
        let mut keys = Vec::new();
        collect_keys(&dir, Path::new(""), &mut keys)
            .await
            .map_err(|_| s3_error!(InternalError, "cannot list objects"))?;
        keys.retain(|k| k.starts_with(prefix));
        keys.sort();
        let truncated = keys.len() > max_keys;
        keys.truncate(max_keys);

        let mut contents = Vec::with_capacity(keys.len());
        for key in &keys {
            let path = self.object_path(bucket, key)?;
            let meta = fs::metadata(&path)
                .await
                .map_err(|_| s3_error!(InternalError, "cannot stat object"))?;
            contents.push(Object {
                key: Some(key.clone()),
                size: Some(i64::try_from(meta.len()).unwrap_or(i64::MAX)),
                last_modified: meta.modified().ok().map(ts),
                ..Default::default()
            });
        }
        Ok(Listed {
            contents,
            truncated,
            max_keys: max_keys as i32,
        })
    }
}

async fn collect_keys(dir: &Path, rel: &Path, out: &mut Vec<String>) -> std::io::Result<()> {
    let mut entries = fs::read_dir(dir).await?;
    while let Some(entry) = entries.next_entry().await? {
        let name = entry.file_name();
        let next_rel = rel.join(&name);
        let meta = entry.metadata().await?;
        if meta.is_dir() {
            Box::pin(collect_keys(&entry.path(), &next_rel, out)).await?;
        } else {
            out.push(next_rel.to_string_lossy().replace('\\', "/"));
        }
    }
    Ok(())
}
