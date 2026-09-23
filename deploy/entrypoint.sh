#!/bin/sh
set -eu
s3box --bind "0.0.0.0:9000" --data-dir /data \
  --access-key "${S3BOX_ACCESS_KEY}" --secret-key "${S3BOX_SECRET_KEY}" &
s3=$!
python3 /opt/s3box/browse.py --root /data --bind "0.0.0.0:9011" &
ui=$!
while kill -0 "$s3" 2>/dev/null && kill -0 "$ui" 2>/dev/null; do
  sleep 2
done
kill "$s3" "$ui" 2>/dev/null || true
exit 1
