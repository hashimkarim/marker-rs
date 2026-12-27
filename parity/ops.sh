#!/usr/bin/env bash
# parity/ops.sh [group ...]: compare the re-implemented numpy, OpenCV, Pillow
# and text operations with the Python packages on random cases.
source "$(dirname "$0")/common.sh"
source "$here/groups.sh"
groups ops "$@"
