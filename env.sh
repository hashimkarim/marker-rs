# Source this before work on the port: it keeps builds, downloads and temporary
# files in one folder. Set MARKER_RS_DATA to have them elsewhere.
export MARKER_RS_DATA="${MARKER_RS_DATA:-/mnt/mir-project/cache/marker-rs}"
export CARGO_HOME="$MARKER_RS_DATA/cargo-home"
export CARGO_TARGET_DIR="$MARKER_RS_DATA/target"
export CARGO_BUILD_JOBS=12
export UV_CACHE_DIR="$MARKER_RS_DATA/uv"
export UV_PYTHON_INSTALL_DIR="$MARKER_RS_DATA/uv-python"
export UV_TOOL_DIR="$MARKER_RS_DATA/tools"
export HF_HOME="$MARKER_RS_DATA/hf"
export XDG_CACHE_HOME="$MARKER_RS_DATA/xdg"
export TMPDIR="$MARKER_RS_DATA/tmp"
export PATH="$MARKER_RS_DATA/tools/bin:$HOME/.cargo/bin:$PATH"
export PDFIUM_LIB="$MARKER_RS_DATA/tools/libpdfium.so"
export ORT_DYLIB_PATH="$MARKER_RS_DATA/tools/libonnxruntime.so"
# No core dumps: systemd stores them on the system disk.
ulimit -S -c 0
