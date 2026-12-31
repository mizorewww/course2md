#!/bin/zsh
# capture.sh PROFILE en|zh paper|ink "page=file.png;…" : runs the app on a demo profile.
set -e
here=${0:A:h}; root=${1:A}
mkdir -p $root/{home,data,hf,qwen}
export HOME=$root/home XDG_CONFIG_HOME=$root/config XDG_CACHE_HOME=$root/cache XDG_DATA_HOME=$root/data XDG_STATE_HOME=$root/state HF_HOME=$root/hf QWEN3_CACHE_DIR=$root/qwen
export COURSE2MD_BIN=$here/bin/course2md COURSE2MD_YTDLP=$here/bin/yt-dlp COURSE2MD_TOOL_PATH=$here/bin:/opt/homebrew/bin:/usr/bin:/bin
export COURSE2MD_LANG=$2 COURSE2MD_CAPTURE_PALETTE=$3 COURSE2MD_CAPTURE="$4" COURSE2MD_VALIDATION_WINDOW=${WINDOW:-1140x780}
export COURSE2MD_CAPTURE_DELAY_MS=${DELAY:-1800}
exec uu-timeout 180 ${APP:-$here/../../target/debug/course2md-desktop}
