#!/bin/sh
# Remplit le cask Homebrew et les manifestes winget pour une release publiée.
#   packaging/manifests.sh 1.3.0
# Écrit packaging/out/homebrew/koudmen.rb et packaging/out/winget/<version>/*.yaml, à copier
# dans le dépôt Koudmen/homebrew-tap (Casks/) et dans une PR à microsoft/winget-pkgs
# (manifests/k/Koudmen/Koudmen/<version>/).
set -eu
version=${1:?usage : packaging/manifests.sh <version>}
here=$(cd "$(dirname "$0")" && pwd)
sums=$(curl -fsSL "https://github.com/Koudmen/koudmen/releases/download/v$version/SHA256SUMS.txt")
sum() { printf '%s\n' "$sums" | awk -v f="$1" '$2 == f || $2 == "*"f { print $1 }'; }
arm=$(sum "Koudmen_${version}_aarch64.dmg")
intel=$(sum "Koudmen_${version}_x64.dmg")
exe=$(sum "koudmen_${version}_x64-setup.exe")
for v in "$arm" "$intel" "$exe"; do
  [ -n "$v" ] || { echo "empreinte manquante dans SHA256SUMS.txt" >&2; exit 1; }
done
fill() {
  sed -e "s/@VERSION@/$version/g" -e "s/@SHA_ARM@/$arm/" -e "s/@SHA_INTEL@/$intel/" \
      -e "s/@SHA_EXE@/$(printf '%s' "$exe" | tr a-f A-F)/" "$1" > "$2"
}
mkdir -p "$here/out/homebrew" "$here/out/winget/$version"
fill "$here/homebrew/koudmen.rb.in" "$here/out/homebrew/koudmen.rb"
for f in "$here"/winget/*.yaml.in; do
  fill "$f" "$here/out/winget/$version/$(basename "$f" .in)"
done
echo "écrit dans $here/out"
