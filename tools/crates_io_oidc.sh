#!/usr/bin/env bash
# Exchanges a GitHub OIDC token for a crates.io trusted-publishing token.
#
# Usage: tools/crates_io_oidc.sh check|publish
# `check` revokes the token at once; `publish` holds it only for `cargo publish --no-verify`.
set -euo pipefail
mode="${1:-check}"
ua='alsoasked-rust-release (service@alsoasked.com)'
jwt="$(curl -sSf -H "Authorization: bearer ${ACTIONS_ID_TOKEN_REQUEST_TOKEN}" \
  "${ACTIONS_ID_TOKEN_REQUEST_URL}&audience=crates.io" | jq -r .value)"
[ -n "$jwt" ] && [ "$jwt" != null ] || { echo "no OIDC JWT" >&2; exit 1; }
echo "::add-mask::$jwt"
response="$(jq -n --arg jwt "$jwt" '{jwt: $jwt}' | curl -sS -w '\n%{http_code}' -X POST \
  -H 'Content-Type: application/json' -H "User-Agent: ${ua}" --data-binary @- \
  https://crates.io/api/v1/trusted_publishing/tokens)"
http_code="${response##*$'\n'}"
body="${response%$'\n'*}"
if [ "$http_code" != "200" ]; then
  echo "crates.io trusted-publishing token exchange failed (HTTP $http_code): $body" >&2
  exit 1
fi
token="$(printf '%s' "$body" | jq -r .token)"
[ -n "$token" ] && [ "$token" != null ] || { echo "crates.io returned no token: $body" >&2; exit 1; }
echo "::add-mask::$token"
revoke() { curl -sSf -X DELETE -H "Authorization: Bearer ${token}" -H "User-Agent: ${ua}" \
  https://crates.io/api/v1/trusted_publishing/tokens || echo "::warning::revoke failed; token expires in 30 min"; }
if [ "$mode" = "check" ]; then
  revoke
  echo "the OIDC exchange returned a token; revoked it"
elif [ "$mode" = "publish" ]; then
  trap revoke EXIT
  CARGO_REGISTRY_TOKEN="$token" cargo publish --no-verify --locked
else
  echo "usage: $0 check|publish" >&2
  exit 2
fi
