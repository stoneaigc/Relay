#!/usr/bin/env bash
# Relay 发布包构建:源码 → relay-v<版本>-linux-<架构>.tar.gz(二进制 + 前端产物 + config + 安装脚本)。
# 在 Linux 服务器(或 CI)的仓库根目录执行:./deploy/build.sh
# 注意：面向发布的正式产物由 .github/workflows/release.yml 通过 cross 构建
# （musl 静态链接、x86_64/arm64 双架构）；本脚本仅用于 Linux 本地调试打包。
# 产物:deploy/dist/relay-v<version>-linux-<arch>.tar.gz
# 部署:上传解包后 sudo ./install.sh(默认装到 /opt/relay,详见 README「部署」)。
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

VERSION="$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')"
case "$(uname -m)" in
  x86_64) ARCH="x86_64" ;;
  aarch64 | arm64) ARCH="arm64" ;;
  *) echo "不支持的架构:$(uname -m)(仅支持 x86_64 / arm64)" >&2; exit 1 ;;
esac
OUT="$ROOT/deploy/dist"
PKG="relay-v${VERSION}-linux-${ARCH}"
STAGE="$OUT/$PKG"

echo "==> [1/4] 构建 admin / portal 前端"
(cd frontend/admin  && npm ci --no-audit --no-fund && npm run build)
(cd frontend/portal && npm ci --no-audit --no-fund && npm run build)

echo "==> [2/4] cargo build --release"
cargo build --release --locked --bin relay

echo "==> [3/4] 组装发布包 $PKG"
rm -rf "$STAGE"
mkdir -p "$STAGE/config" "$STAGE/frontend/admin" "$STAGE/frontend/portal"
cp target/release/relay "$STAGE/relay"
cp -r frontend/admin/dist  "$STAGE/frontend/admin/dist"
cp -r frontend/portal/dist "$STAGE/frontend/portal/dist"
cp config/default.toml "$STAGE/config/"
cp deploy/install.sh deploy/upgrade.sh deploy/relay-cli.sh deploy/relay.service "$STAGE/"
cp README.md "$STAGE/"

echo "==> [4/4] 打包 tar.gz"
mkdir -p "$OUT"
tar -czf "$OUT/$PKG.tar.gz" -C "$OUT" "$PKG"
rm -rf "$STAGE"

echo
echo "==> 完成:$OUT/$PKG.tar.gz"
echo "    上传到目标服务器后:"
echo "      tar xzf $PKG.tar.gz && cd $PKG"
echo "      sudo ./install.sh          # 安装/升级(默认 /opt/relay,可用 INSTALL_DIR 覆盖)"
