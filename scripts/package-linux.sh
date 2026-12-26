#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
[[ $(uname -sm) == 'Linux x86_64' ]] || { echo 'Linux x86_64 required' >&2; exit 1; }
version=$(tr -d '\r' < Cargo.toml | sed -n 's/^version = "\([0-9.]*\)"$/\1/p')
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo 'Invalid version' >&2; exit 1; }
name="ModelScope-Manager-${version}-linux-x86_64.tar.xz"
build=$(mktemp -d)
trap 'rm -rf -- "$build"' EXIT
out="$build/ModelScope-Manager"
mkdir -p "$out/licenses" "$out/embedded-tools"/{7zip,aria2-next} dist
vendor=target/linux-vendor
mkdir -p "$vendor"
fetch() {
    if [[ ! -f $1 ]]; then
        curl --fail --location --retry 3 --proto '=https' --proto-redir '=https' "$2" -o "$build/download"
        echo "$3  $build/download" | sha256sum --check -
        mv "$build/download" "$1"
    fi
    echo "$3  $1" | sha256sum --check -
}
fetch "$vendor/aria2-next" https://github.com/AnInsomniacy/aria2-next/releases/download/v3.1.5/aria2-next-3.1.5-linux-x86_64 628dc97a0b467e108050e8a454b88ec9e94014605bbc1145a458a9a2de64f119
fetch "$vendor/upstream7z.tar.xz" https://github.com/ip7z/7zip/releases/download/26.06/7z2606-linux-x64.tar.xz 2b539cf067b2ad48e1baa5093dbaa8818b73542d1222a0ffde9dc5f2922ea62e
install -m755 "$vendor/aria2-next" "$out/embedded-tools/aria2-next/"
install -m644 embedded-tools/aria2-next/COPYING "$out/embedded-tools/aria2-next/"
tar -xJf "$vendor/upstream7z.tar.xz" -C "$out/embedded-tools/7zip" 7zz readme.txt History.txt License.txt
chmod 755 "$out/embedded-tools/7zip/7zz"
"$out/embedded-tools/aria2-next/aria2-next" --version | grep 'aria2-next version 3.1.5'
"$out/embedded-tools/7zip/7zz" i | grep '7-Zip (z) 26.06'
cargo build --locked --release -p modelscope-manager
install -m755 "${CARGO_TARGET_DIR:-target}/release/modelscope-manager" "$out/"
install -m644 README.md Project.md Changelog.md LICENSE THIRD_PARTY_NOTICES.md "$out/"
install -m644 licenses/{LGPL-2.1,RUST-DEPENDENCIES}.txt "$out/licenses/"
cargo tree --locked -e normal --prefix none -f '{p}|{l}|{r}' | sed 's/ (\*)$//' | grep -v ' (/' | LC_ALL=C sort -u > "$out/licenses/LINUX-DEPENDENCIES.txt"
while IFS='|' read -r package license repo; do
    crate=${package% v*}
    number=${package##* v}
    if ! grep -qF "$crate $number |" licenses/RUST-DEPENDENCIES.txt; then
        for path in "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/"$crate-$number"/{LICENSE*,COPYING*,LICENCE*}; do
            [[ -f $path ]] || continue
            printf '\n%s %s %s\n' "$package" "$license" "${path##*/}"
            cat "$path"
        done
    fi
done < "$out/licenses/LINUX-DEPENDENCIES.txt" > "$out/licenses/LINUX-LICENSES.txt"
tar --owner=0 --group=0 --numeric-owner -C "$build" -cJf "$build/$name" ModelScope-Manager
tar -tJf "$build/$name" > "$build/manifest"
grep -Fx 'ModelScope-Manager/modelscope-manager' "$build/manifest"
mv "$build/$name" "dist/$name"
(cd dist && sha256sum "$name" > "$name.sha256" && sha256sum --check "$name.sha256")
