set -x
root=$PWD; app=$root/benchmarks/compose-vs-cranpose/cranpose-app
sudo apt-get install -y -qq libxcb-damage0-dev libxcb-present-dev libxcb-res0-dev libxcb1-dev pkg-config x11-utils > /dev/null
lscpu | grep "Model name"
(cd $app && cargo build --release --features cranpose-core/diagnostics --bin perf-compare > /tmp/build.log 2>&1; e=$?; tail -3 /tmp/build.log; exit $e) || exit 1
export TRIAL_TREE=$root TRIAL_ROOT=/tmp/trial TRIAL_PERF=0 TRIAL_STAY=4 XAUTHORITY=/tmp/xauth RUST_LOG=warn
touch /tmp/xauth; Xvfb :7 -screen 0 1920x1080x24 -auth /tmp/xauth > /dev/null 2>&1 & sleep 2
export DISPLAY=:7
python3 walltrial.py 8 $app/target/release/perf-compare all encode0:PROBE_ENCODE_OPS=300 scene0:PROBE_SCENE_NODES=1500 2>&1 | cut -c1-700
grep -a telemetry /tmp/trial/app.log | head; ls /tmp/trial
