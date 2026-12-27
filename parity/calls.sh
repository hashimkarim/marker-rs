#!/usr/bin/env bash
# parity/calls.sh [group ...]: compare Marker's string functions with Python on
# random arguments.
source "$(dirname "$0")/common.sh"
# scikit-learn adds partial sums in the order its threads finish, so with more
# than one thread Python does not always agree with itself.
export OMP_NUM_THREADS=1
# Python's own default is a folder of its installation.
export OUTPUT_DIR=conversion_results
source "$here/groups.sh"
groups calls "$@"
