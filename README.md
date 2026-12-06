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

## 上传完整性

PutObject 按流写入独立临时文件并增量计算 ETag，接收完成后原子替换目标。同一 key 并发上传各自隔离，最终对象为其中一次完整上传；断流、长度不匹配或取消请求保留原对象并清理临时文件。上传要求 bucket 已存在。暂存位于数据根目录，不进入对象列表。进程被强制终止可能留下根目录临时文件，不会发布为对象。

定向验证：`cargo test upload_tests`。当前 GetObject/HeadObject 仍整文件读取，ListObjects 续页、分片上传、原生版本和生命周期尚未完整支持；部署方应设置文件大小上限并按实际使用接口验证兼容性。业务资料版本和归档由上层应用管理。
