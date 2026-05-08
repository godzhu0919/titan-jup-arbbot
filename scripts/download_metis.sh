#!/usr/bin/env bash
set -e

REPO="jup-ag/metis-binary"

# =========================
# 脚本所在目录
# =========================
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# =========================
# 自动判断系统 & 架构
# =========================
OS="$(uname -s | tr '[:upper:]' '[:lower:]')"
ARCH="$(uname -m)"

case "$ARCH" in
  x86_64|amd64) ARCH="x86_64" ;;
  aarch64|arm64) ARCH="aarch64" ;;
esac

case "$OS" in
  linux*)   OS_KEY="unknown-linux" ;;
  darwin*)  OS_KEY="apple-darwin" ;;
  *)        OS_KEY="" ;;
esac

RECOMMEND_KEY="${ARCH}-${OS_KEY}"

echo "检测到系统: $OS / $ARCH"
echo "推荐架构关键字: $RECOMMEND_KEY"
echo

# =========================
# 安装 fzf（如需要）
# =========================
install_fzf() {
  echo "⚠ 未检测到 fzf，开始自动安装 ..."

  if command -v apt >/dev/null 2>&1; then
    sudo apt update && sudo apt install -y fzf
  elif command -v dnf >/dev/null 2>&1; then
    sudo dnf install -y fzf
  elif command -v yum >/dev/null 2>&1; then
    sudo yum install -y fzf
  elif command -v brew >/dev/null 2>&1; then
    brew install fzf
  else
    echo "❌ 无法自动安装 fzf"
    exit 1
  fi
}

# =========================
# 安装 unzip（如需要）
# =========================
ensure_unzip() {
  command -v unzip >/dev/null 2>&1 && return

  echo "⚠ 未检测到 unzip，开始自动安装 ..."

  if command -v apt >/dev/null 2>&1; then
    sudo apt update && sudo apt install -y unzip
  elif command -v dnf >/dev/null 2>&1; then
    sudo dnf install -y unzip
  elif command -v yum >/dev/null 2>&1; then
    sudo yum install -y unzip
  else
    echo "❌ 无法自动安装 unzip"
    exit 9
  fi
}



command -v fzf >/dev/null 2>&1 || install_fzf
command -v fzf >/dev/null 2>&1 || { echo "❌ fzf 不可用"; exit 2; }

# =========================
# 选择版本
# =========================
echo "正在获取版本列表 ..."

TAGS=$(curl -s "https://api.github.com/repos/${REPO}/releases" \
  | grep -oP '"tag_name": "\K[^"]+')

[ -z "$TAGS" ] && { echo "❌ 获取版本失败"; exit 3; }

TAG=$(echo "$TAGS" | fzf \
  --height=40% \
  --reverse \
  --prompt="选择 Metis 版本 > ")

[ -z "$TAG" ] && { echo "❌ 未选择版本"; exit 4; }

# =========================
# 获取 assets
# =========================
ASSETS=$(curl -s "https://api.github.com/repos/${REPO}/releases/tags/${TAG}" \
  | grep -oP '"name": "\K[^"]+')

[ -z "$ASSETS" ] && { echo "❌ 未找到构建文件"; exit 5; }

# =========================
# 推荐架构置顶（兼容老 fzf）
# =========================
SORTED_ASSETS=$(echo "$ASSETS" | awk -v key="$RECOMMEND_KEY" '
  $0 ~ key { print "0|" $0; next }
  { print "1|" $0 }
' | sort | cut -d'|' -f2-)

ASSET=$(echo "$SORTED_ASSETS" | fzf \
  --height=40% \
  --reverse \
  --prompt="选择要下载的文件 > " \
  --header="已为你推荐当前系统架构（排在最前）")

[ -z "$ASSET" ] && { echo "❌ 未选择文件"; exit 6; }

OUTFILE="${SCRIPT_DIR}/${ASSET}"
DOWNLOAD_URL="https://github.com/${REPO}/releases/download/${TAG}/${ASSET}"

# =========================
# 已存在文件处理
# =========================
if [ -f "$OUTFILE" ]; then
  ACTION=$(printf "跳过\n覆盖\n取消" | fzf --prompt="文件已存在，选择操作 > ")
  case "$ACTION" in
    跳过)
      echo "⏭ 已跳过下载"
      exit 0
      ;;
    覆盖)
      echo "♻ 覆盖已有文件"
      ;;
    *)
      echo "❌ 已取消"
      exit 7
      ;;
  esac
fi

# =========================
# 下载
# =========================
echo
echo "版本:   $TAG"
echo "文件:   $ASSET"
echo "保存到: $OUTFILE"
echo

curl -L "$DOWNLOAD_URL" -o "$OUTFILE"

echo
echo "✔ 下载完成"

# =========================
# 自动解压
# =========================
EXTRACT_DIR="${SCRIPT_DIR}/metis-${TAG}"

echo
echo "准备解压..."

# 已存在解压目录处理
if [ -d "$EXTRACT_DIR" ]; then
  ACTION=$(printf "跳过\n覆盖\n取消" | fzf --prompt="解压目录已存在，选择操作 > ")
  case "$ACTION" in
    跳过)
      echo "⏭ 跳过解压"
      exit 0
      ;;
    覆盖)
      echo "♻ 覆盖解压目录"
      rm -rf "$EXTRACT_DIR"
      ;;
    *)
      echo "❌ 已取消"
      exit 8
      ;;
  esac
fi

mkdir -p "$EXTRACT_DIR"

case "$OUTFILE" in
  *.zip)
    ensure_unzip
    unzip -q "$OUTFILE" -d "$EXTRACT_DIR"
    ;;
  *.tar.gz|*.tgz)
    tar -xzf "$OUTFILE" -C "$EXTRACT_DIR"
    ;;
  *.tar.xz)
    tar -xJf "$OUTFILE" -C "$EXTRACT_DIR"
    ;;
  *.tar.bz2)
    tar -xjf "$OUTFILE" -C "$EXTRACT_DIR"
    ;;
  *)
    echo "❌ 未知压缩格式，无法解压: $OUTFILE"
    exit 10
    ;;
esac

echo "✔ 解压完成: $EXTRACT_DIR"

# =========================
# 解压成功后删除压缩包
# =========================
echo "🧹 删除压缩包: $OUTFILE"
if [ "$(ls -A "$EXTRACT_DIR")" ]; then
  rm -f "$OUTFILE"
fi

# =========================
# 优化 1/2/3：定位 metis-binary + 确保可执行 + 统一软链接
# =========================

echo
echo "🔍 查找 metis-binary ..."

# 在解压目录中查找 metis-binary（避免 __MACOSX 干扰）
METIS_BIN=$(find "$EXTRACT_DIR" -type f -name "metis-binary" ! -path "*/__MACOSX/*" | head -n 1)

if [ -z "$METIS_BIN" ]; then
  echo "❌ 未在解压目录中找到 metis-binary"
  exit 11
fi

echo "✔ 找到 metis-binary: $METIS_BIN"

# -------------------------
# 优化 2：确保可执行
# -------------------------
if [ ! -x "$METIS_BIN" ]; then
  echo "🔧 设置 metis-binary 为可执行"
  chmod +x "$METIS_BIN"
fi

# -------------------------
# 优化 3：创建统一入口软链接
# -------------------------
LINK_PATH="${SCRIPT_DIR}/metis-binary"

echo "🔗 更新软链接: $LINK_PATH -> $METIS_BIN"
ln -sf "$METIS_BIN" "$LINK_PATH"

echo "✔ metis-binary 统一入口已就绪"

# =========================
# 记录版本信息
# =========================
VERSION_INFO_FILE="${SCRIPT_DIR}/metis_download_version.info"
cat > "$VERSION_INFO_FILE" <<EOF
tag=${TAG}
asset=${ASSET}
downloaded_at=$(date -u +"%Y-%m-%dT%H:%M:%SZ")
outfile=${OUTFILE}
extract_dir=${EXTRACT_DIR}
link=${LINK_PATH}
EOF

echo "ℹ 已将当前版本信息写入: $VERSION_INFO_FILE"
