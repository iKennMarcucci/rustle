#!/bin/bash
set -euo pipefail

openssl="/usr/bin/openssl"

fail() {
  printf 'rustle-sign: %s\n' "$1" >&2
  exit 1
}

[ "$#" -ge 2 ] || fail "usage: sign.sh <certificate.der> <file>..."
[ -n "${SIGNING_P12:-}" ] && [ -n "${SIGNING_PASSWORD:-}" ] ||
  fail "SIGNING_P12 and SIGNING_PASSWORD must be set."
certificate="$1"
shift

open_p12() {
  printf '%s' "$SIGNING_P12" | base64 --decode | "$openssl" pkcs12 -passin env:SIGNING_PASSWORD "$@"
}

open_p12 -nokeys -clcerts | "$openssl" x509 -outform DER | cmp -s - "$certificate" ||
  fail "The signing key does not belong to $certificate."

for file in "$@"; do
  "$openssl" cms -sign -binary -md sha256 -nosmimecap -outform DER -in "$file" -out "$file.p7s" \
    -signer <(open_p12 -nokeys -clcerts) -inkey <(open_p12 -nocerts -nodes)
  "$openssl" cms -verify -binary -inform DER -in "$file.p7s" -content "$file" -out /dev/null \
    -certfile <("$openssl" x509 -inform DER -in "$certificate") -nointern -noverify ||
    fail "The signature of $file does not verify."
  printf 'signed %s\n' "$file"
done
