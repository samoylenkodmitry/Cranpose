#!/system/bin/sh
# One launch and its measurement window, run on the device so no adb round
# trip lands inside them.
# Usage: perf_window.sh PACKAGE PROCESSES LAYER RUN_S INTERVAL_S GFXINFO(0|1) START...
# The script reads the clock (a LAUNCH line), runs `am start -W START...`,
# finds the app's processes (a PIDS line) and its buffer layer (LAYER lines),
# and measures until RUN_S seconds after the start command on /proc/uptime's
# clock, so every run lasts the same from its launch. A start the system
# refused ends the script with LAUNCH_FAILED; an app whose processes or layer
# are not there FIND_S seconds after the start command returned, with
# NO_PROCESS or NO_LAYER. A slow app runs the whole span as every app does.
# PROCESSES is `main`, the process named PACKAGE, or `every`, every process
# whose name starts with PACKAGE but its zygote, the one named PACKAGE first
# (a browser): the first is the one that must stay alive.
# LAYER is an extended regular expression that a layer's whole name matches;
# the first layer that matches is measured.
# At the end, WHOLE lists every process of PACKAGE (named PACKAGE, or
# PACKAGE:name for its other processes), with the CPU it spent since it
# started: the app's whole run from its launch. After each process's STAT, a
# SPEED line sums the time its living threads ran at each clock, where the
# kernel keeps it (`time_in_state`): PID, then for each group of cores that share
# a clock its name, the ticks and the sum of ticks times kHz.
#
# Two CLOCKS lines, read before the start command and after the run, tell how
# far /proc/uptime is ahead of the clock on which SurfaceFlinger dates presents.
#
# Each interval also reads every process's CPU ticks and resident pages (PU,
# PS and PM lines) with the shell's own `read`, which starts no process, so
# the samples cost the device next to nothing.
#
# SurfaceFlinger keeps only the last frames of a layer: 128 on Android 10, 64
# on Android 17, which is half a second at 120 Hz. The poller starts as soon
# as the layer is there, before anything else the window does, and reads the
# layer every INTERVAL_S, so pick it below that span; the slower clock and
# thermal samples run beside it and never delay a poll. The host merges the
# polls and counts any two that fail to overlap. A host that polls after the
# start command comes too late when adb answers slowly: on the Huawei Mate 20
# X on 2026-11-15 the first frames had left the history by then, and
# launches read as 2 to 3.6 s without a frame.
PKG=$1
PROCESSES=$2
LAYER_PATTERN=$3
RUN_S=$4
INTERVAL=$5
GFX=$6
shift 6
FIND_S=10

# The Mali GPU's active cycles every 100 ms, read by a process of its own
# from before the launch to the run's end where the phone has the reader
# (`mali_cycles/`): its M lines come at the end of the output.
MALI_READER=/data/local/tmp/mali_cycles
MALI_LOG=/data/local/tmp/perf_window_mali.$$
LATENCY_LOG=/data/local/tmp/perf_window_latency.$$
STOP=/data/local/tmp/perf_window_stop.$$
POLL=/data/local/tmp/perf_window_poll.$$
CPU_LOG=/data/local/tmp/perf_window_cpu.$$
PIDS_LOG=/data/local/tmp/perf_window_pids.$$
CPU=
MALI=
POLLER=
stop_mali() {
  if [ -n "$MALI" ]; then
    kill "$MALI" 2>/dev/null
    wait "$MALI" 2>/dev/null
    MALI=
  fi
}
# Ends what samples beside the run and removes its files.
clean_up() {
  if [ -n "$CPU" ]; then
    kill "$CPU" 2>/dev/null
    wait "$CPU" 2>/dev/null
  fi
  if [ -n "$POLLER" ]; then
    kill "$POLLER" 2>/dev/null
    wait "$POLLER" 2>/dev/null
  fi
  stop_mali
  rm -f "$PIDS_LOG" "$CPU_LOG" "$LATENCY_LOG" "$STOP" "$POLL" "$MALI_LOG"
}
# An adb that drops the script closes its output, so the next line it prints
# ends it (PIPE). The samplers write to files: nothing else would end them.
trap 'clean_up; exit 1' HUP INT PIPE TERM
end_early() {
  echo "$1"
  clean_up
  exit 0
}
if [ -x "$MALI_READER" ]; then
  # The start command and the search for the app take 10 s each at most. The
  # reader ends by itself where nothing is left to end it.
  "$MALI_READER" 100 "$(awk -v run="$RUN_S" 'BEGIN { print int(run) + 60 }')" > "$MALI_LOG" 2>&1 &
  MALI=$!
fi

# One process reads the time awake and the time since the boot at one moment.
# The whole answer is read, so no dump runs on beside the launch.
clocks() { echo "CLOCKS $(dumpsys gfxinfo com.android.systemui | grep '^Uptime: ')"; }
CLOCKS=$(clocks)

process_cpu() {
  read -r stat 2>/dev/null < /proc/$pid/stat || return
  echo "STAT $stat"
  cat /proc/$pid/task/*/time_in_state 2>/dev/null | awk -v pid="$pid" '
    /^cpu/ { cores = $1; next }
    { ticks[cores] += $2; at_khz[cores] += $1 * $2 }
    END { printf "SPEED %s", pid; for (cores in ticks) printf " %s %.0f %.0f", cores, ticks[cores], at_khz[cores]; print "" }'
  for task in /proc/$pid/task/*; do
    if read -r stat 2>/dev/null < "$task/stat"; then echo "TASK $stat"; fi
  done
}

# A clock or thermal query can outlast the measurement. Read CPU ticks
# on a separate timer so they cover the same span as the presents.
cpu_window() {
  sleep "$RUN_S" &
  timer=$!
  trap 'kill "$timer" 2>/dev/null; exit 1' HUP INT TERM
  wait "$timer" || exit 1
  trap - HUP INT TERM
  read -r known 2>/dev/null < "$PIDS_LOG" || known=
  read -r up idle < /proc/uptime
  echo "T1 $up"
  echo WHOLE
  # The list of running processes can take over 100 ms on a TV. Read
  # the app first, then look for children that started after launch.
  for pid in $known; do process_cpu; done
  pids=$(ps -A -o PID,NAME | awk -v package="$PKG" '$2 == package || index($2, package ":") == 1 { print $1 }')
  for pid in $pids; do
    case " $known " in
      *" $pid "*) continue ;;
    esac
    process_cpu
  done
  echo WHOLE_END
}

read -r LAUNCHED idle < /proc/uptime
cpu_window > "$CPU_LOG" &
CPU=$!
echo "LAUNCH $LAUNCHED"
started=$(am start -W "$@" 2>&1)
echo "$started"
echo "$CLOCKS"
case "$started" in
  *"Status: ok"* | *"Status: timeout"*) ;;
  *) end_early LAUNCH_FAILED ;;
esac
END=$(awk -v launched="$LAUNCHED" -v run="$RUN_S" 'BEGIN { printf "%.2f", launched + run }')

app_pids() {
  if [ "$PROCESSES" = main ]; then
    pidof "$PKG" | cut -d' ' -f1
  else
    ps -A -o PID,NAME | awk -v package="$PKG" '
      index($2, package) == 1 && $2 !~ /_zygote$/ { if ($2 == package) main = $1; else rest = rest " " $1 }
      END { if (main) print main rest }'
  fi
}

# Newer Android lists each layer as `RequestedLayerState{name parentId=...}`.
app_layers() {
  dumpsys SurfaceFlinger --list | awk -v pattern="$LAYER_PATTERN" '
    { sub(/^ +/, ""); sub(/^RequestedLayerState[{]/, ""); sub(/ parentId=.*/, "") }
    $0 ~ ("^(" pattern ")$") { print }'
}

before() { awk -v now="$(cut -d' ' -f1 /proc/uptime)" -v end="$1" 'BEGIN { exit !(now < end) }'; }

found_by=$(awk -v now="$(cut -d' ' -f1 /proc/uptime)" -v wait="$FIND_S" 'BEGIN { printf "%.2f", now + wait }')
PIDS=
LAYERS=
while :; do
  if [ -z "$PIDS" ]; then
    PIDS=$(app_pids)
    if [ -n "$PIDS" ]; then echo "$PIDS" > "$PIDS_LOG"; fi
  fi
  [ -n "$LAYERS" ] || LAYERS=$(app_layers)
  if [ -n "$PIDS" ] && [ -n "$LAYERS" ]; then break; fi
  # Android still shows the system splash when the app has drawn no buffer by
  # the run's deadline. Keep the live process's CPU and its zero frames.
  if [ -n "$PIDS" ] && ! before "$END"; then
    case "$started" in
      *"Status: timeout"*)
        if dumpsys SurfaceFlinger --list | grep -Fq "Splash Screen $PKG#"; then
          echo SPLASH_ONLY
          break
        fi ;;
    esac
  fi
  if ! before "$found_by"; then
    if [ -z "$PIDS" ]; then end_early NO_PROCESS; else end_early NO_LAYER; fi
  fi
  sleep 0.1
done
echo "PIDS $PIDS"
if [ -n "$LAYERS" ]; then echo "$LAYERS" | sed 's/^/LAYER /'; fi
LAYER=$(echo "$LAYERS" | head -n 1)
# The Mali GPU clock where the kernel exposes it (kHz on the Pixel 9 Pro);
# the Kirin 980 reports its clocks on the F line instead.
MALI_CLOCK=/sys/class/misc/mali0/device/cur_freq

thermal() {
  echo "THERMAL_BEGIN $(cat /proc/uptime)"
  dumpsys thermalservice | sed -n '/Current temperatures from HAL/,$p'
  echo "THERMAL_END"
}

latency() {
  [ -n "$LAYER" ] || return 0
  echo "LAT_BEGIN $(cat /proc/uptime)"
  dumpsys SurfaceFlinger --latency "$LAYER"
  echo "LAT_END"
}

# The poller ends when the script says so, 5 s past the run's end, or when the
# script is gone; then it cleans up in its place. It asks with the shell's own
# commands, which start no process.
(
  while [ -n "$LAYER" ] && [ ! -e "$STOP" ]; do
    if ! kill -0 $$ 2>/dev/null; then
      clean_up
      break
    fi
    read -r up idle < /proc/uptime
    [ "${up%%.*}" -lt $((${END%%.*} + 5)) ] || break
    latency > "$POLL"
    cat "$POLL"
    sleep "$INTERVAL"
  done
) > "$LATENCY_LOG" &
POLLER=$!
if [ "$GFX" = 1 ]; then dumpsys gfxinfo $PKG reset > /dev/null; fi
thermal
i=0
read_node() { cat "$1" 2>/dev/null || echo -; }
# The last interval can be shorter than the others.
until_end() {
  awk -v now="$(cut -d' ' -f1 /proc/uptime)" -v end="$END" -v step="$INTERVAL" \
    'BEGIN { left = end - now; if (left > step) left = step; if (left < 0) left = 0; printf "%.2f", left }'
}
while before "$END"; do
  sleep "$(until_end)"
  read -r up idle < /proc/uptime
  echo "PU $up"
  for pid in $PIDS; do
    if [ -r /proc/$pid/stat ]; then
      read -r stat < /proc/$pid/stat
      read -r pages < /proc/$pid/statm
      echo "PS $stat"
      echo "PM $pid $pages"
    fi
  done
  # Current clocks, then the caps thermal management applies to them; a
  # node the shell cannot read (the CPU caps, after some reboots) is "-".
  echo "F $(read_node /sys/class/devfreq/gpufreq/cur_freq) $(read_node /sys/class/devfreq/ddrfreq/cur_freq) $(read_node /sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq) $(read_node /sys/devices/system/cpu/cpu4/cpufreq/scaling_cur_freq) $(read_node /sys/devices/system/cpu/cpu6/cpufreq/scaling_cur_freq) $(read_node /sys/class/devfreq/gpufreq/max_freq) $(read_node /sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq) $(read_node /sys/devices/system/cpu/cpu4/cpufreq/scaling_max_freq) $(read_node /sys/devices/system/cpu/cpu6/cpufreq/scaling_max_freq)"
  if [ -r "$MALI_CLOCK" ]; then echo "G $(cat $MALI_CLOCK)"; fi
  i=$((i+1))
  if [ $((i % 4)) = 0 ]; then thermal; fi
done
if ! wait "$CPU"; then
  CPU=
  clean_up
  echo "CPU sampler failed" >&2
  exit 1
fi
CPU=
stop_mali
cat "$CPU_LOG"
clocks
touch "$STOP"
wait "$POLLER"
POLLER=
latency >> "$LATENCY_LOG"
cat "$LATENCY_LOG"
cat "$MALI_LOG" 2>/dev/null
clean_up
thermal
if [ "$GFX" = 1 ]; then
  echo GFX_BEGIN
  dumpsys gfxinfo $PKG
  echo GFX_END
fi
