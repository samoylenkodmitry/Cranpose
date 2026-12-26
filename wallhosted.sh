# wallhosted.sh: the first frame of the still wall at tier 20: callgrind of its start with the encoding, and the app's stage times
set -x
root=$PWD; app=$root/benchmarks/compose-vs-cranpose/cranpose-app; export CARGO_PROFILE_RELEASE_DEBUG=line-tables-only CARGO_PROFILE_RELEASE_STRIP=none
sudo apt-get install -y -qq valgrind > /dev/null
lscpu | grep "Model name"
(cd $app && cargo build --release --example steady_frames --bin perf-compare > /tmp/build.log 2>&1; e=$?; tail -3 /tmp/build.log; exit $e) || exit 1
b=$app/target/release; export LP_NO_RAST=1 PERF_FONTS=$root/benchmarks/compose-vs-cranpose/fonts PERF_CHAT=$root/benchmarks/compose-vs-cranpose/chat-assets
$b/examples/steady_frames --warmup=0 --frames=0 --scenario=wall --tier=20 --present-images=1 --density=1 --print-stats 2>&1 | tail -4
for i in 1 2 3 4 5 6; do
  echo "== launch $i"
  RUST_LOG=info CRANPOSE_FRAME_STAGE_TELEMETRY_MS=0 CRANPOSE_UPDATE_STAGE_TELEMETRY_MS=0 CRANPOSE_DESKTOP_FRAME_TELEMETRY_MS=0 CRANPOSE_WGPU_RENDER_STAGE_TELEMETRY_MS=0 xvfb-run -a -s "-screen 0 1920x1080x24" timeout 4 $b/perf-compare --scenario=wall --tier=20 --freeze=0 > /tmp/launch.log 2>&1; wc -l /tmp/launch.log; grep -aiE "telemetry|first_frame|panick|\[.*-stage\]|error" /tmp/launch.log | head -8 | cut -c1-600; [ $i = 1 ] && head -30 /tmp/launch.log | cut -c1-200
done
valgrind --tool=callgrind --callgrind-out-file=/tmp/wall.out --toggle-collect='steady_frames::start*' $b/examples/steady_frames --warmup=0 --frames=0 --scenario=wall --tier=20 --present-images=1 --density=1 2>&1 | tail -4
ls -la /tmp/wall.out
set +x; echo BEGIN64; xz -9 -c /tmp/wall.out | base64 -w 400; echo END64
