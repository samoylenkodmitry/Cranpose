set -x
root=$PWD; app=$root/benchmarks/compose-vs-cranpose/cranpose-app
sudo apt-get install -y -qq libxcb-damage0-dev libxcb-present-dev libxcb-res0-dev libxcb1-dev pkg-config x11-utils > /dev/null
lscpu | grep "Model name"
(cd $app && CARGO_PROFILE_RELEASE_DEBUG=line-tables-only CARGO_PROFILE_RELEASE_STRIP=none cargo build --release --features cranpose-core/diagnostics --bin perf-compare > /tmp/build.log 2>&1; e=$?; tail -3 /tmp/build.log; exit $e) || exit 1
export TRIAL_TREE=$root TRIAL_ROOT=/tmp/trial TRIAL_PERF=0 TRIAL_STAY=4 XAUTHORITY=/tmp/xauth RUST_LOG=warn
touch /tmp/xauth; Xvfb :7 -screen 0 1920x1080x24 -auth /tmp/xauth > /dev/null 2>&1 & sleep 2
export DISPLAY=:7
python3 walltrial.py 6 $app/target/release/perf-compare all encode0:PROBE_ENCODE_OPS=300 scene0:PROBE_SCENE_NODES=1500 2>&1 | cut -c1-900
sudo apt-get install -y -qq linux-tools-$(uname -r) linux-tools-common > /tmp/apt.log 2>&1; tail -2 /tmp/apt.log; sudo sysctl -q kernel.perf_event_paranoid=-1 kernel.kptr_restrict=0
export PERF_FONTS=$root/benchmarks/compose-vs-cranpose/fonts PERF_CHAT=$root/benchmarks/compose-vs-cranpose/chat-assets WINIT_X11_SCALE_FACTOR=1
perf record -F 9000 -e cpu-clock -g -o /tmp/perf.data timeout 3 $app/target/release/perf-compare --scenario=wall --tier=20 --freeze=1 > /tmp/rec.log 2>&1; tail -2 /tmp/rec.log
perf report -i /tmp/perf.data --no-children --comm perf-compare -g none --stdio 2>/dev/null | grep -v "^#" | head -90 | cut -c1-200
echo CHILDREN; perf report -i /tmp/perf.data --children --comm perf-compare -g none --stdio 2>/dev/null | grep -v "^#" | grep -E "render|collect|scene_builder|layout_phase|build_frame|encode|page_fault|submit|prepare|upload" | head -60 | cut -c1-200
