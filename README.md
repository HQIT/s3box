# s3box

Lightweight **S3-compatible** object store backed by a local directory. Not tied to any product (kanban, MAPS, etc.).

Protocol (SigV4 / XML / presigned URLs) is handled by [s3s](https://github.com/s3s-project/s3s). This crate implements a filesystem backend.

**First cut:** `GetObject` `PutObject` `HeadObject` `ListObjects`/`ListObjectsV2` `CreateBucket` `HeadBucket` `GetBucketLocation` `ListBuckets` `DeleteObject`. Presign is the standard AWS SigV4 query style — use any S3 SDK.

## Run

```bash
s3box --bind 0.0.0.0:9000 --data-dir ./data \
  --access-key s3box --secret-key s3boxsecret
```

Path-style endpoint: `http://127.0.0.1:9000`.

## License

Apache-2.0
