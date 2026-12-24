#!/bin/bash
set -euo pipefail

openssl="/usr/bin/openssl"
folder="$1"
name="${2:-Rustle throwaway}"

mkdir -p "$folder"
password="$("$openssl" rand -hex 16)"
cat > "$folder/request.cnf" <<REQUEST
[req]
distinguished_name = subject
x509_extensions = signing
prompt = no
[subject]
CN = $name
[signing]
basicConstraints = critical, CA:false
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
REQUEST
"$openssl" req -x509 -newkey rsa:3072 -nodes -sha256 -days 2 -config "$folder/request.cnf" \
  -keyout "$folder/key.pem" -out "$folder/certificate.pem" 2> /dev/null
"$openssl" x509 -in "$folder/certificate.pem" -outform DER -out "$folder/certificate.der"
"$openssl" pkcs12 -export -inkey "$folder/key.pem" -in "$folder/certificate.pem" \
  -passout "pass:$password" -out "$folder/signing.p12"
base64 < "$folder/signing.p12" | tr -d '\r\n' > "$folder/signing.p12.base64"
printf '%s' "$password" > "$folder/password.txt"
rm "$folder/request.cnf" "$folder/key.pem" "$folder/certificate.pem" "$folder/signing.p12"
