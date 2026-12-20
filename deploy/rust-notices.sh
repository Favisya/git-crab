#!/bin/sh
# Copy the license files shipped by Cargo crates while the registry is mounted.
set -eu
dest=/usr/share/doc/gitcrab/rust
mkdir -p "$dest"
cargo tree --locked -p forge-server -e normal,build --prefix none --format '{p}' > /tmp/tree
awk '$2 ~ /^v[0-9]/ && $1 != "forge-server" {print $1 "-" substr($2,2)}' /tmp/tree |
    sort -u > "$dest/crates.txt"
test -s "$dest/crates.txt"
while read -r crate; do
    for src in "$CARGO_HOME"/registry/src/*/"$crate"; do
        test -d "$src" || exit 1
        mkdir -p "$dest/$crate"
        for file in "$src"/LICENSE* "$src"/COPYING* "$src"/NOTICE* "$src"/LICENCE* "$src"/licenses; do
            if [ -e "$file" ]; then
                cp -rL "$file" "$dest/$crate/"
            fi
        done
    done
done < "$dest/crates.txt"
