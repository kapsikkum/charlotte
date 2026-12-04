#!/bin/sh
set -eu
exec env CHARLOTTE_MODULE_PATH=/app/lib/charlotte/modules \
  /app/libexec/charlotte "$@"
