#!/bin/bash
# Compile the production window with a private benchmark entry point.
set -euo pipefail
root=$(mktemp -d)
mkdir "$root/gui"
for entry in android scripts Cargo.toml Cargo.lock adapters common host packaging licenses LICENSE COPYRIGHT.md THIRD_PARTY_LICENSES.md; do
    ln -s "$PWD/$entry" "$root/$entry"
done
cp -r gui/{Cargo.toml,src} "$root/gui/"
cp scripts/benchmarks/camera_tab.rs "$root/gui/src/"
sed -i 's/^fn main() -> eframe::Result {/fn installed_main() -> eframe::Result {/' "$root/gui/src/main.rs"
printf '\nmod camera_tab;\nfn main() -> eframe::Result { camera_tab::run() }\n' >> "$root/gui/src/main.rs"
# A distinct target name keeps the installed application's build output untouched.
mv "$root/gui/src/main.rs" "$root/gui/src/camera_trial.rs"
printf '\n[[bin]]\nname="camera-trial"\npath="src/camera_trial.rs"\n' >> "$root/gui/Cargo.toml"
CARGO_BUILD_JOBS=3 nice -n 15 cargo build --manifest-path "$root/Cargo.toml" --locked --offline \
    --release --target-dir "$PWD/target" -p blent-gui --bin camera-trial
