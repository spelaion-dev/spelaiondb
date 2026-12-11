#!/usr/bin/env bash
# `docker compose up` for the test services, tried again when it fails (SDB-647). On GitHub's
# runners a container sometimes does not start ("unable to apply cgroup configuration") or an
# image pull is cut off, and neither is the change's fault. ci.yml and smoke-linux.yml use it:
#
#   bash .github/workflows/compose-up.sh -d --wait SERVICE...    # what follows `up`
#
# Up to three attempts; each one starts what is not running and leaves the rest as it is. An
# attempt that runs out of time is not repeated: something hangs, and there is no time for
# another fifteen minutes.
#
# It lives next to the workflows so that `.github/CODEOWNERS` covers it.
# `compose-up.test.sh` tests it with a fake docker (COMPOSE_UP_DOCKER, COMPOSE_UP_PAUSE and
# COMPOSE_UP_LIMIT are only for that test).
set -euo pipefail

read -ra docker <<< "${COMPOSE_UP_DOCKER:-docker}"
pause=${COMPOSE_UP_PAUSE:-20}
limit=${COMPOSE_UP_LIMIT:-900}
attempts=3

for ((attempt = 1; attempt <= attempts; attempt++)); do
  code=0
  timeout --kill-after=30s "$limit" "${docker[@]}" compose -f testing/docker/compose.yaml up "$@" || code=$?
  if [ "$code" -eq 0 ]; then exit 0; fi
  # 124: `timeout` ended it; 137: it had to kill it.
  if [ "$code" -eq 124 ] || [ "$code" -eq 137 ]; then
    echo "::error title=Test services::docker compose up was still running after $limit s."
    exit "$code"
  fi
  if [ "$attempt" -lt "$attempts" ]; then
    echo "::warning title=Test services::docker compose up failed (exit $code), attempt $attempt of $attempts. Trying again in $pause s."
    sleep "$pause"
  fi
done
echo "::error title=Test services::docker compose up failed $attempts times (exit $code)."
exit "$code"
