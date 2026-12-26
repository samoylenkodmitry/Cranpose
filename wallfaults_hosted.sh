set -x
root=$PWD; app=$root/benchmarks/compose-vs-cranpose/cranpose-app
sudo apt-get install -y -qq libxcb-damage0-dev libxcb-present-dev libxcb-res0-dev libxcb1-dev pkg-config x11-utils > /dev/null
lscpu | grep "Model name"
(cd $app && RUSTFLAGS='-C force-frame-pointers=yes' CARGO_PROFILE_RELEASE_DEBUG=line-tables-only CARGO_PROFILE_RELEASE_STRIP=none cargo build --release --features cranpose-core/diagnostics --bin perf-compare > /tmp/build.log 2>&1; e=$?; tail -3 /tmp/build.log; exit $e) || exit 1
export TRIAL_TREE=$root TRIAL_ROOT=/tmp/trial TRIAL_PERF=0 TRIAL_STAY=4 XAUTHORITY=/tmp/xauth RUST_LOG=warn
touch /tmp/xauth; Xvfb :7 -screen 0 1920x1080x24 -auth /tmp/xauth > /dev/null 2>&1 & sleep 2
export DISPLAY=:7
python3 walltrial.py 5 $app/target/release/perf-compare all encode0:PROBE_ENCODE_OPS=300 scene0:PROBE_SCENE_NODES=1500 noshown:PROBE_NO_SHOWN=1 2>&1 | cut -c1-900
sudo apt-get install -y -qq linux-tools-$(uname -r) linux-tools-common > /tmp/apt.log 2>&1; tail -2 /tmp/apt.log; sudo sysctl -q kernel.perf_event_paranoid=-1 kernel.kptr_restrict=0
export PERF_FONTS=$root/benchmarks/compose-vs-cranpose/fonts PERF_CHAT=$root/benchmarks/compose-vs-cranpose/chat-assets WINIT_X11_SCALE_FACTOR=1
P="$app/target/release/perf-compare --scenario=wall --tier=20 --freeze=1"
perf record -e page-faults -c 1 -g -o /tmp/pf.data timeout 3 $P > /tmp/rec.log 2>&1; tail -1 /tmp/rec.log
perf record -F 5000 -e cpu-clock -g -o /tmp/perf.data timeout 3 $P > /tmp/rec.log 2>&1; tail -1 /tmp/rec.log
M=$(perf report -i /tmp/pf.data --no-children -s tid -g none --stdio 2>/dev/null | grep -v "^#" | head -8); echo "$M"
for d in pf perf; do echo "=== $d threads"; perf report -i /tmp/$d.data --no-children -s comm,tid -g none --stdio 2>/dev/null | grep -v "^#" | head -12
echo "=== $d self"; perf report -i /tmp/$d.data --no-children -s sym -g none --stdio 2>/dev/null | grep -v "^#" | head -60 | cut -c1-210
echo "=== $d children"; perf report -i /tmp/$d.data --children -s sym -g none --stdio 2>/dev/null | grep -v "^#" | grep -E "cranpose|wgpu|page_fault|perf_compare" | head -150 | cut -c1-210; done
perf script -i /tmp/pf.data -F ip,sym 2>/dev/null | awk 'BEGIN{RS=""}{n=split($0,l,"\n"); k=""; c=0; for(i=1;i<=n&&c<7;i++){s=l[i]; sub(/^ *[0-9a-f]+ /,"",s); sub(/\+0x.*/,"",s); if(s ~ /cranpose|wgpu/){k=k" < "substr(s,1,90); c++}} a[k]++} END{for(k in a) print a[k], k}' | sort -rn | head -70 | cut -c1-600
