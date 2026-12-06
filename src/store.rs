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
        if !self.bucket_dir(&input.bucket)?.is_dir() {
            return Err(s3_error!(NoSuchBucket, "bucket does not exist"));
        }
        let path = self.object_path(&input.bucket, &input.key)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .await
                .map_err(|_| s3_error!(InternalError, "cannot create prefix"))?;
        }
        // Keep staging outside buckets so incomplete uploads never appear in listings.
        // TempPath removes the staging file on error or future cancellation.
        let temporary = tempfile::NamedTempFile::new_in(&self.root)
            .map_err(|_| s3_error!(InternalError, "cannot create upload file"))?;
        let (file, temporary_path) = temporary.into_parts();
        let mut file = fs::File::from_std(file);
        let mut hash = Md5::new();
        let mut length: i64 = 0;
        if let Some(mut body) = input.body {
            while let Some(chunk) = body.try_next().await
                .map_err(|_| s3_error!(IncompleteBody, "failed to read complete body"))?
            {
                length = length.checked_add(chunk.len() as i64)
                    .ok_or_else(|| s3_error!(EntityTooLarge, "object too large"))?;
                file.write_all(&chunk).await
                    .map_err(|_| s3_error!(InternalError, "cannot write object"))?;
                hash.update(&chunk);
            }
        }
        if input.content_length.is_some_and(|expected| expected != length) {
            return Err(s3_error!(IncompleteBody, "content length mismatch"));
        }
        file.sync_all().await
            .map_err(|_| s3_error!(InternalError, "cannot sync object"))?;
        drop(file);
        fs::rename(&temporary_path, &path).await
            .map_err(|_| s3_error!(InternalError, "cannot publish object"))?;
        Ok(S3Response::new(PutObjectOutput {
            e_tag: Some(ETag::Strong(format!("{:x}", hash.finalize()))),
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


#[cfg(test)]
mod upload_tests {
    use super::*;
    use futures::{stream, StreamExt};
    use std::sync::Arc;
    use tokio::sync::Barrier;

    fn s3_request<T>(input: T) -> S3Request<T> {
        S3Request { input, method: Default::default(), uri: Default::default(),
            headers: Default::default(), extensions: Default::default(),
            credentials: None, region: None, service: None, trailing_headers: None }
    }
    async fn setup() -> (tempfile::TempDir, FileStore) {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("bucket")).await.unwrap();
        let store = FileStore::new(dir.path());
        (dir, store)
    }
    fn request(body: StreamingBlob) -> S3Request<PutObjectInput> {
        s3_request(PutObjectInput { bucket: "bucket".into(), key: "document".into(), body: Some(body), ..Default::default() })
    }
    fn chunks(data: Vec<Bytes>) -> StreamingBlob {
        StreamingBlob::wrap(stream::iter(data.into_iter().map(Ok::<_, std::io::Error>)))
    }
    async fn no_staging(dir: &Path) {
        let mut entries = fs::read_dir(dir).await.unwrap();
        let mut count = 0;
        while let Some(entry) = entries.next_entry().await.unwrap() {
            assert!(entry.file_type().await.unwrap().is_dir()); count += 1;
        }
        assert_eq!(count, 1);
    }

    #[tokio::test]
    async fn chunked_and_empty_upload_have_correct_content_and_etag() {
        let (dir, store) = setup().await;
        let bytes = "中文资料".as_bytes();
        let result = store.put_object(request(chunks(bytes.chunks(2).map(Bytes::copy_from_slice).collect()))).await.unwrap();
        assert_eq!(format!("{:?}", result.output.e_tag.unwrap()), format!("{:?}", etag_of(bytes)));
        assert_eq!(fs::read(dir.path().join("bucket/document")).await.unwrap(), bytes);
        store.put_object(request(chunks(vec![]))).await.unwrap();
        assert_eq!(fs::metadata(dir.path().join("bucket/document")).await.unwrap().len(), 0);
        no_staging(dir.path()).await;
    }

    #[tokio::test]
    async fn failed_body_and_length_mismatch_preserve_existing_object() {
        let (dir, store) = setup().await;
        fs::write(dir.path().join("bucket/document"), b"original").await.unwrap();
        let body = StreamingBlob::wrap(stream::iter(vec![Ok(Bytes::from_static(b"partial")), Err(std::io::Error::other("connection lost"))]));
        assert!(store.put_object(request(body)).await.is_err());
        let mut req = request(chunks(vec![Bytes::from_static(b"short")]));
        req.input.content_length = Some(100);
        assert!(store.put_object(req).await.is_err());
        assert_eq!(fs::read(dir.path().join("bucket/document")).await.unwrap(), b"original");
        no_staging(dir.path()).await;
    }

    #[tokio::test]
    async fn simultaneous_same_key_uploads_publish_complete_objects() {
        let (dir, store) = setup().await;
        let barrier = Arc::new(Barrier::new(2));
        let mut tasks = Vec::new();
        for value in [b'a', b'b'] {
            let store = store.clone(); let barrier = barrier.clone();
            tasks.push(tokio::spawn(async move {
                let first = stream::once(async move {
                    barrier.wait().await;
                    Ok::<_, std::io::Error>(Bytes::from(vec![value; 65536]))
                });
                let rest = stream::iter((0..4).map(move |_| Ok::<_, std::io::Error>(Bytes::from(vec![value; 65536]))));
                store.put_object(request(StreamingBlob::wrap(first.chain(rest)))).await.unwrap();
            }));
        }
        for task in tasks { task.await.unwrap(); }
        let data = fs::read(dir.path().join("bucket/document")).await.unwrap();
        assert_eq!(data.len(), 5 * 65536);
        assert!(data.iter().all(|v| *v == data[0]));
        no_staging(dir.path()).await;
    }

    #[tokio::test]
    async fn cancelled_upload_is_invisible_and_cleaned_up() {
        let (dir, store) = setup().await;
        let body = StreamingBlob::wrap(stream::iter(vec![Ok::<_, std::io::Error>(Bytes::from_static(b"partial"))]).chain(stream::pending()));
        let mut future = Box::pin(store.put_object(request(body)));
        assert!(tokio::time::timeout(std::time::Duration::from_millis(50), &mut future).await.is_err());
        assert!(store.list_prefix("bucket", None, None).await.unwrap().contents.is_empty());
        let buckets = store.list_buckets(s3_request(ListBucketsInput::default())).await.unwrap();
        assert_eq!(buckets.output.buckets.unwrap().len(), 1);
        drop(future);
        no_staging(dir.path()).await;
    }

    #[tokio::test]
    async fn upload_does_not_create_missing_bucket() {
        let (dir, store) = setup().await;
        let mut req = request(chunks(vec![])); req.input.bucket = "missing".into();
        assert!(store.put_object(req).await.is_err());
        assert!(!dir.path().join("missing").exists());
        no_staging(dir.path()).await;
    }
}
