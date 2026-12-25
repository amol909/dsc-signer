#!/bin/bash
# Makes simulated tokens in .dev/ for the tests. It does not change the system.
# Needs: git, cmake, a C++ compiler and OpenSSL 3.
set -euo pipefail
cd "$(dirname "$0")/.."
root=$PWD
src=$root/.dev/softhsm-src
openssl_dir=${OPENSSL_ROOT_DIR:-$(brew --prefix openssl@3 2>/dev/null || echo /usr)}
export PATH="$openssl_dir/bin:$PATH"

if [ ! -d "$src" ]; then
  git clone -q --depth 1 --branch 2.7.0 https://github.com/softhsm/SoftHSMv2.git "$src"
fi
util=$src/build/src/bin/util/softhsm2-util
if [ ! -x "$util" ]; then
  cmake -S "$src" -B "$src/build" -DCMAKE_BUILD_TYPE=Release \
    -DOPENSSL_ROOT_DIR="$openssl_dir" -DWITH_CRYPTO_BACKEND=openssl \
    -DBUILD_TESTS=OFF -DWITH_MIGRATE=OFF
  cmake --build "$src/build" -j4
fi
lib=$(find "$src/build/src/lib" -name "libsofthsm2.dylib" -o -name "libsofthsm2.so" | head -1)

out=$root/.dev/test-tokens
rm -rf "$out"
mkdir -p "$out/tokens" "$out/pki"
cd "$out/pki"

ca() { # file, name, issuer file (empty for the root)
  openssl req -new -newkey rsa:2048 -nodes -keyout "$1.key" -subj "/C=IN/O=Test only/CN=$2" -out "$1.csr" 2>/dev/null
  printf 'basicConstraints=critical,CA:TRUE\nkeyUsage=critical,keyCertSign,cRLSign\nsubjectKeyIdentifier=hash\n' > "$1.ext"
  if [ -z "$3" ]; then signer=(-key "$1.key"); else signer=(-CA "$3.pem" -CAkey "$3.key" -CAcreateserial); fi
  openssl x509 -req -in "$1.csr" -extfile "$1.ext" -days 3650 "${signer[@]}" -out "$1.pem" 2>/dev/null
}
leaf() { # file, name, key usage, key type, dates
  local file=$1 name=$2 usage=$3 key=$4; shift 4
  openssl genpkey -out "$file.key" -quiet $key
  openssl req -new -key "$file.key" -subj "/C=IN/O=Personal/CN=$name" -out "$file.csr"
  printf 'basicConstraints=CA:FALSE\nkeyUsage=critical,%s\nsubjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid\n' "$usage" > "$file.ext"
  openssl x509 -req -in "$file.csr" -extfile "$file.ext" -CA ca.pem -CAkey ca.key -CAcreateserial "$@" -out "$file.pem" 2>/dev/null
}
rsa="-algorithm RSA -pkeyopt rsa_keygen_bits:2048"
ec="-algorithm EC -pkeyopt ec_paramgen_curve:P-256"
signing=digitalSignature,nonRepudiation
ca root "Test Root" ""
ca ca "Test CA" root
leaf asha "ASHA TEST" $signing "$rsa" -days 730
leaf asha-encrypt "ASHA TEST" keyEncipherment "$rsa" -days 730
leaf ravi "RAVI TEST" $signing "$rsa" -days 730
leaf meera "MEERA TEST" $signing "$ec" -days 730
leaf old "OLD TEST" $signing "$rsa" -not_before 20200101000000Z -not_after 20220101000000Z

export SOFTHSM2_CONF=$out/softhsm2.conf
token() { # label, then file:id for each key
  local label=$1; shift
  # Each token has its own folder. The tests copy a folder to "connect" a token.
  mkdir -p "$out/tokens/$label"
  printf 'directories.tokendir = %s\nobjectstore.backend = file\nlog.level = ERROR\n' "$out/tokens/$label" > "$SOFTHSM2_CONF"
  "$util" --module "$lib" --init-token --free --label "$label" --pin 123456 --so-pin 12345678 >/dev/null
  for item in "$@"; do
    "$util" --module "$lib" --import "${item%:*}.key" --token "$label" --label key --id "${item#*:}" --pin 123456 >/dev/null
    "$util" --module "$lib" --import "${item%:*}.pem" --import-type cert --token "$label" --label cert --id "${item#*:}" --pin 123456 >/dev/null
  done
  for item in "ca:c1" "root:c2"; do
    "$util" --module "$lib" --import "${item%:*}.pem" --import-type cert --token "$label" --label ca --id "${item#*:}" --pin 123456 >/dev/null
  done
}
token asha asha:01 asha-encrypt:02
token ravi ravi:01
token meera meera:01
token old old:01
rm "$SOFTHSM2_CONF"
ln -sf "$lib" "$out/driver"
echo "Ready: $out"
