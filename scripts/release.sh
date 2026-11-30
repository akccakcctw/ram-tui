#!/bin/sh
# 打出 release tarball：dist/ram-tui-<版本>.tar.gz，裡面是 bin/ram-tui（arm64 + x86_64 的 universal binary）、LICENSE、README.md。
# 上傳到 GitHub release 後，把印出的 sha256 填進 Homebrew formula。
set -eu
cd "$(dirname "$0")/.."
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
# 路徑不寫進執行檔：同一份原始碼在哪台機器、哪個目錄打都一樣
export RUSTFLAGS="--remap-path-prefix=$PWD=. --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=cargo"
for target in aarch64-apple-darwin x86_64-apple-darwin; do
  cargo build --release --locked --target "$target"
done
STAGE=dist/ram-tui-$VERSION
rm -rf "$STAGE" && mkdir -p "$STAGE/bin"
lipo -create -output "$STAGE/bin/ram-tui" target/aarch64-apple-darwin/release/ram-tui target/x86_64-apple-darwin/release/ram-tui
cp LICENSE README.md "$STAGE/"
# 固定 mtime、擁有者，gzip 不寫時間戳：同一份原始碼每次打出來 sha256 都一樣
find "$STAGE" -exec touch -t 202601010000 {} +
COPYFILE_DISABLE=1 tar --uid 0 --gid 0 --uname root --gname wheel -cf - -C dist "ram-tui-$VERSION" | gzip -n -9 > "$STAGE.tar.gz"
rm -rf "$STAGE"
echo "$STAGE.tar.gz"
shasum -a 256 "$STAGE.tar.gz" | cut -d' ' -f1
