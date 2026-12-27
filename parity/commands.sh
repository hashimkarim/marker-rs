#!/usr/bin/env bash
# parity/commands.sh [case ...]: run Marker's commands and the port's with the
# same arguments, and compare the files they write, their standard output,
# their usage errors and their exit codes.
set -uo pipefail
source "$(dirname "$0")/../env.sh"
D=$MARKER_RS_DATA work=$D/tmp/commands
export HOME=$D/home OUTPUT_DIR=out TORCH_DEVICE=cpu
export INDRA_OCR_MODEL_DIR=$(echo "$D"/hf/hub/models--datalab-to--indra-ocr/snapshots/*)
rm -rf "$work"; mkdir -p "$work"/in/{sub/deeper,.hidden}
files=("$D"/bench/sub10/*.pdf)
cp "${files[@]:0:4}" "$work/in"; cp "${files[@]:4:2}" "$work/in/sub"; cp "${files[6]}" "$work/in/sub/deeper"; cp "${files[7]}" "$work/in/.hidden"
echo "no pdf" > "$work/in/broken.pdf"; echo note > "$work/in/note.txt"
one=../../in/$(basename "${files[0]}") two=../../in/$(basename "${files[1]}")
echo '{"output_format": "html", "paginate_output": true}' > "$work/config.json"

declare -A cases=(
  [markdown]="marker_single $one"
  [html]="marker_single $two --output_format html --output_dir other/place --mode no_ocr"
  [json]="marker_single $one --output_format json --mode auto --add_block_ids"
  [chunks]="marker_single $two --output_format chunks --page_range 0 --keep_headers_footers"
  [config]="marker_single $one --config_json ../../config.json --disable_image_extraction --mode no_ocr"
  [stdout]="marker_single $one --stdout --disable_ocr"
  [tables]="marker_single $two --converter_cls marker.converters.table.TableConverter --stdout"
  [ocr]="marker_single $two --converter_cls marker.converters.ocr.OCRConverter"
  [steps]="marker_single $one --processors marker.processors.table.TableProcessor,marker.processors.text.TextProcessor"
  [png]="OUTPUT_IMAGE_FORMAT=PNG marker_single $two --mode no_ocr; OUTPUT_IMAGE_FORMAT=png marker_single $one --mode no_ocr --output_format json"
  [webp]="OUTPUT_IMAGE_FORMAT=WEBP marker_single $two --mode no_ocr --output_format html"
  [tiff]="OUTPUT_IMAGE_FORMAT=TIFF marker_single $two --mode no_ocr; OUTPUT_IMAGE_FORMAT=BMP marker_single $one --mode no_ocr"
  [encoding]="OUTPUT_ENCODING=latin-1 marker_single $two --mode no_ocr; OUTPUT_ENCODING=utf-16 marker_single $one --mode no_ocr"
  [folder]="marker ../../in --mode no_ocr --workers 2"
  [recursive]="marker ../../in -r --workers 2 --output_format json"
  [chunk]="marker ../../in -r --num_chunks 3 --chunk_idx 1 --disable_multiprocessing --mode no_ocr"
  [again]="marker ../../in -r --max_files 3 --skip_existing --mode no_ocr --workers 2; marker ../../in -r --skip_existing --mode no_ocr --max_tasks_per_worker 1 --workers 2"
  [file]="marker $one --mode no_ocr"
  [empty]="marker ../../in/none"
  [skill]="marker --skill; marker_single --install_skill agents; marker --install_skill agents/marker"
  [usage]="marker; marker_single; marker_single nothing.pdf; marker_single $one --page_range x; marker --mod fast; marker_single --version; marker --help; marker_single config --help"
)
run() { # side name bin
  local dir=$work/$1/$2 line; mkdir -p "$dir"; cd "$dir" || return
  tr ';' '\n' <<< "${cases[$2]}" | while read -r line; do
    read -ra words <<< "$line"; vars=()
    while [[ ${words[0]} == *=* ]]; do vars+=("${words[0]}"); words=("${words[@]:1}"); done
    nice env "${vars[@]}" "$3/${words[0]}" "${words[@]:1}" >> stdout.txt 2> "../$2.log"
    code=$?
    echo "$code $line" >> exit-codes.txt
    [[ $code != 2 ]] || cat "../$2.log" >> usage.txt
  done
  # times and working folders differ
  # Marker has no --extract_figures: its three lines of help are the only addition.
  [[ $1 != rs ]] || sed -i '/^  --extract_figures  /,/^ *version\.$/d' stdout.txt
  sed -i -E "s/ in [0-9.]+s \([0-9.]+ pages\/sec\)//; s|$work/$1/|/|" stdout.txt
}
[[ $# -gt 0 ]] || set -- $(printf '%s\n' "${!cases[@]}" | sort)
status=0
for name in "$@"; do
  run py "$name" "$D/envs/marker/bin" & run rs "$name" "$D/target/release" & wait
  if diff -r "$work/py/$name" "$work/rs/$name" > "$work/$name.diff"; then
    echo "$name: equal, $(find "$work/rs/$name" -type f | wc -l) files"
  else
    echo "$name: DIFFERENT"; head -c 1500 "$work/$name.diff"; status=1
  fi
done
exit $status
