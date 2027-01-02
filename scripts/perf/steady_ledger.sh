#!/usr/bin/env bash
# The steady-frame ledger (decision 5 of #2247): for every bench layout, the
# `malloc` and `realloc` calls, the blocks left live, the bytes that memcpy
# copies and the bytes that `realloc` keeps a steady frame; for the still
# wall's start the same a layout node, and its allocator calls by group
# (scripts/perf/steady_ledger_groups.txt). Compared with
# scripts/perf/steady_ledger_budget.txt.
#
#   steady_ledger.sh                     build this checkout, measure, compare;
#                                        exit 1 when a value rises past its
#                                        budget plus its spread (and 2% of
#                                        the budget for bytes) in each of
#                                        three runs: a row above its budget
#                                        is counted again
#   steady_ledger.sh --heap-spread       count the instructions of this
#                                        checkout's build with the heap
#                                        moved by each of HEAP_SHIFTS bytes;
#                                        print the `instructions` budget
#                                        lines: each row's highest and spread.
#                                        Pointer-keyed hash maps probe by
#                                        where the heap lies, which any
#                                        change of the binary moves.
#   steady_ledger.sh --repeats N         measure N times; print the budget
#                                        lines: each value's highest and spread
#   steady_ledger.sh --ab BASE HEAD      build HEAD, print the difference a
#                                        row from BASE, with the callgrind
#                                        instructions of eight windows and
#                                        the functions behind each change of
#                                        them; the
#                                        host keeps each BASE built and
#                                        measured in ~/hotpath/base/SHA for
#                                        every later A/B
#   steady_ledger.sh --base BASE         only build and measure BASE there
#   --host H                             with --ab or --base: build and run
#                                        on host H over ssh (valgrind runs
#                                        on Linux)
#   --rows "ROW ROW..."                  with --ab: measure the head in these
#                                        rows alone and build only their
#                                        binaries, for a diff that reaches no
#                                        other row; the output names the rows
#                                        left out. The base keeps all rows
#                                        with --repeats: measure these rows
#                                        alone, for the budgets of new rows
#   --size SCRIPT                        with --ab, also run SCRIPT BASE HEAD
#                                        here (a code size A/B) and print it
#   --dir DIR                            builds and runs (default:
#                                        target/steady-ledger; with --host, a
#                                        path on H, default steady-ledger)
#   steady_ledger.sh --compare ROWS BUDGET GROUPS
#                                        compare a rows file with a budget
#   steady_ledger.sh --lower BUDGET ROWS...
#                                        cut each budget that fell in all of
#                                        these rows files (`--repeats` writes
#                                        DIR/rows-1.txt and so on)
#
# The parts of an A/B whose sides are built on machines of their own
# (.github/workflows/ledger-ab.yml, which ledger_ab.sh starts); --rows holds
# for both sides:
#
#   steady_ledger.sh --build-one SIDE TAR
#                                        build the tree of TAR as SIDE, `base`
#                                        or `head`: DIR/bin/SIDE-*
#   steady_ledger.sh --ab-built          measure both sides of DIR/bin here and
#                                        print the same difference
#
# The builds of one side take ~/hotpath/fatlto.lock once for all of them, one
# side at a time a host. A base is measured under a lock of its own, once: a
# second A/B from it waits for the rows of the first.
#
# The `steady_frames` example of the bench app counts the calls with
# stats_alloc. valgrind's DHAT in copy mode counts the bytes that memcpy
# copies, in one run: a copy whose stack holds the example's `start` or
# `steady_frames` belongs to that phase. A deep layout's stack can pass the
# 500 frames that valgrind keeps; such copies count as the run's minus a run
# with no counted frames; the starts of two runs differ a little. The bytes
# that `realloc` keeps (the smaller of its old and new size, which it copies
# when it moves the block) the bench's global allocator counts with its
# calls, on the Rust heap: other threads' C allocations, a GPU driver's,
# follow their timing. DHAT in heap mode places the start's calls in their
# groups. The rows of FRAMEBUFFER_ROWS run the `framebuffer_frame` bench, the
# pixel path of the ESP32 boards, in their 16-bit pixels under DHAT alone: a
# run minus a run of no frames, its allocator calls from valgrind's trace. An
# A/B also counts their instructions in RGBA bytes, the pixels watchOS draws,
# as the rows with -rgba. Needs valgrind 3.15 or newer and python3.
set -euo pipefail

# The measured window of every row: the frames after the start that run
# first, and the frames counted. framebuffer_frame warms up 60 frames itself.
readonly WARMUP_FRAMES=60
readonly COUNTED_FRAMES=60
# The rows whose cards move their blur radius with sin(2t), a period of pi
# seconds (189 frames at 60 Hz), warm up through one whole period: the
# scratch atlases first reach their largest packing inside it, and those
# textures belong to the launch, not to a steady frame.
readonly PERIOD_ROWS=" blurs-present blur-shader-present backdrop-miss-present blurs-64-present blur-shader-64-present backdrop-miss-64-present "
readonly PERIOD_WARMUP_FRAMES=189

# The rows: a name, its bench binary, its window function, then the command
# line for that layout.
readonly LAYOUTS=(
    "wall-t20 steady_frames steady_frames::steady_frames --scenario=wall --tier=20"
    "wall-t20-a11y steady_frames steady_frames::steady_frames --scenario=wall --tier=20 --semantics-every=60"
    "wall-t20-present steady_frames steady_frames::steady_frames --scenario=wall --tier=20 --present-images=3"
    "wall-burst-present steady_frames steady_frames::steady_frames --scenario=wall --tier=8 --present-images=6 --force-full-repaint"
    "wall-large-text-present steady_frames steady_frames::steady_frames --scenario=wall --tier=12 --font-scale=1.6 --present-images=3"
    "patchwork-t17 steady_frames steady_frames::steady_frames --scenario=patchwork --tier=17 --chat=inline"
    "patchwork-t11-present steady_frames steady_frames::steady_frames --scenario=patchwork --tier=11 --chat=inline --present-images=3"
    "gauntlet-t16 steady_frames steady_frames::steady_frames --scenario=gauntlet --tier=16"
    "gauntlet-t12 steady_frames steady_frames::steady_frames --scenario=gauntlet --tier=12"
    "gauntlet-t12-a11y steady_frames steady_frames::steady_frames --scenario=gauntlet --tier=12 --semantics-every=60"
    "gauntlet-t12-present steady_frames steady_frames::steady_frames --scenario=gauntlet --tier=12 --present-images=3"
    "feed steady_frames steady_frames::steady_frames --scenario=feed --speed=12000 --fcols=4 --ui=0.3"
    "feed-dense-present steady_frames steady_frames::steady_frames --scenario=feed --speed=16000 --fcols=8 --ui=0.15 --present-images=3"
    "ticker steady_frames steady_frames::steady_frames --scenario=ticker --quotes=72"
    "ticker-wide steady_frames steady_frames::steady_frames --scenario=ticker --quotes=1184 --density=2.625"
    "ticker-present steady_frames steady_frames::steady_frames --scenario=ticker --quotes=72 --present-images=3"
    "particles steady_frames steady_frames::steady_frames --scenario=particles --particles=20000"
    "layers steady_frames steady_frames::steady_frames --scenario=layers --tcols=12 --trows=22"
    "counters-present steady_frames steady_frames::steady_frames --scenario=counters --tcols=24 --trows=60 --present-images=3"
    "blurs-present steady_frames steady_frames::steady_frames --scenario=blurs --tcols=4 --trows=6 --present-images=3"
    "blur-shader-present steady_frames steady_frames::steady_frames --scenario=blur_shader --tcols=4 --trows=6 --present-images=3"
    "backdrop-hit-present steady_frames steady_frames::steady_frames --scenario=backdrop_hit --tcols=4 --trows=6 --present-images=3"
    "backdrop-miss-present steady_frames steady_frames::steady_frames --scenario=backdrop_miss --tcols=4 --trows=6 --present-images=3"
    "shadows-present steady_frames steady_frames::steady_frames --scenario=shadows --tcols=4 --trows=6 --present-images=3"
    "borders-present steady_frames steady_frames::steady_frames --scenario=borders --tcols=2 --trows=2 --depth=24 --present-images=3"
    "blurs-64-present steady_frames steady_frames::steady_frames --scenario=blurs --tcols=8 --trows=8 --present-images=3"
    "blur-shader-64-present steady_frames steady_frames::steady_frames --scenario=blur_shader --tcols=8 --trows=8 --present-images=3"
    "backdrop-hit-64-present steady_frames steady_frames::steady_frames --scenario=backdrop_hit --tcols=8 --trows=8 --present-images=3"
    "backdrop-miss-64-present steady_frames steady_frames::steady_frames --scenario=backdrop_miss --tcols=8 --trows=8 --present-images=3"
    "shadows-64-present steady_frames steady_frames::steady_frames --scenario=shadows --tcols=8 --trows=8 --present-images=3"
    "shadows-grid-present steady_frames steady_frames::steady_frames --scenario=shadows --tcols=8 --trows=12 --density=1 --present-images=3"
    "grid steady_frames steady_frames::steady_frames --scenario=grid --rows=30 --cols=12"
    "grid-layer steady_frames steady_frames::steady_frames --scenario=grid_layer --rows=30 --cols=12"
    "grid-wide steady_frames steady_frames::steady_frames --scenario=grid --rows=150 --cols=12"
    "deep steady_frames steady_frames::steady_frames --scenario=deep --depth=40 --chips=6"
    "deep-layer steady_frames steady_frames::steady_frames --scenario=deep_layer --depth=40 --chips=6"
    "charts steady_frames steady_frames::steady_frames --scenario=charts --charts=28 --points=200"
    "sparklines-present steady_frames steady_frames::steady_frames --scenario=charts --charts=60 --points=24 --present-images=3"
    "article-present steady_frames steady_frames::steady_frames --scenario=article --present-images=3"
    "paragraphs-present steady_frames steady_frames::steady_frames --scenario=article --glyphs=200 --rows=60 --present-images=3"
    "paragraph-present steady_frames steady_frames::steady_frames --scenario=paragraph --words=1800 --present-images=3"
    # Six images let more uploads wait for the GPU between buffer maps.
    "paragraph-burst-present steady_frames steady_frames::steady_frames --scenario=paragraph --words=1800 --present-images=6"
    # A short text keeps the map requests while it cuts the work of shaping.
    "paragraph-short-present steady_frames steady_frames::steady_frames --scenario=paragraph --words=4 --present-images=3"
    # Two of 1,800 texts that share one parent change: a cost that follows the
    # parent's other texts shows here.
    "words-present steady_frames steady_frames::steady_frames --scenario=sung-words --words=1800 --present-images=3"
    # The same with a glow behind the sung word: a text whose drawn area is not
    # known draws the whole window here.
    "words-glow-present steady_frames steady_frames::steady_frames --scenario=sung-words --words=1800 --glow=true --present-images=3"
    "labels-present steady_frames steady_frames::steady_frames --scenario=labels --rows=60 --cols=20 --present-images=3"
    # The same dense text changes without offscreen layers isolate layout work.
    "labels-dense-present steady_frames steady_frames::steady_frames --scenario=labels --rows=95 --cols=40 --present-images=3"
    "labels-pressure-present steady_frames steady_frames::steady_frames --scenario=labels --rows=129 --cols=64 --present-images=3"
    # Six full batches and a short tail expose growth hidden by the last batch.
    "atlas-labels-present steady_frames steady_frames::steady_frames --scenario=atlas-labels --rows=49 --cols=32 --present-images=3"
    # Dense rows force each new cell past shelves that no longer have room.
    "atlas-dense-present steady_frames steady_frames::steady_frames --scenario=atlas-labels --rows=95 --cols=40 --present-images=3"
    # More than twice the layout pool, with a final row after two full pools.
    "atlas-pressure-present steady_frames steady_frames::steady_frames --scenario=atlas-labels --rows=129 --cols=64 --present-images=3"
    "movable-lazy movable_content movable_content::steady_frames --steady-ledger --case=lazy_movable_scroll"
    "movable-heavy movable_content movable_content::steady_frames --steady-ledger --case=lazy_movable_heavy"
    "movable-context-menu movable_content movable_content::steady_frames --steady-ledger --case=lazy_context_menu_scroll"
    "movable-flip movable_content movable_content::steady_frames --steady-ledger --case=movable_parent_flip"
    "movable-unordered movable_content movable_content::steady_frames --steady-ledger --case=movable_unordered_dispose"
    "parked-run-once movable_content movable_content::steady_frames --steady-ledger --case=parked_run_once"
    "idle-recycle-frames movable_content movable_content::steady_frames --steady-ledger --case=idle_recycle_frames"
    "node-sources movable_content movable_content::steady_frames --steady-ledger --case=node_sources"
    "node-sources-wide movable_content movable_content::steady_frames --steady-ledger --case=node_sources_wide"
    "node-sources-after-spill movable_content movable_content::steady_frames --steady-ledger --case=node_sources_after_spill"
    "block-churn-2k movable_content movable_content::steady_frames --steady-ledger --case=block_churn_2k"
    "interleaved-keys movable_content movable_content::steady_frames --steady-ledger --case=interleaved_keys"
    "single-insert-kept-tail movable_content movable_content::steady_frames --steady-ledger --case=single_insert_kept_tail"
    "front-part movable_content movable_content::steady_frames --steady-ledger --case=front_part"
    "front-eight-parts movable_content movable_content::steady_frames --steady-ledger --case=front_eight_parts"
    "front-panels movable_content movable_content::steady_frames --steady-ledger --case=front_panels"
    "reversed-children movable_content movable_content::steady_frames --steady-ledger --case=reversed_children"
    "reversed-rows movable_content movable_content::steady_frames --steady-ledger --case=reversed_rows"
    "recycled-parents movable_content movable_content::steady_frames --steady-ledger --case=recycled_parents"
    "recycled-parents-2k movable_content movable_content::steady_frames --steady-ledger --case=recycled_parents_2k"
    "fresh-nodes-4k movable_content movable_content::steady_frames --steady-ledger --case=fresh_nodes"
    "measure-readers-4k movable_content movable_content::steady_frames --steady-ledger --case=measure_readers"
    "reader-leaves-4k movable_content movable_content::steady_frames --steady-ledger --case=reader_leaves"
    "frame-effects-1k movable_content movable_content::steady_frames --steady-ledger --case=frame_effects"
    "selected-texts movable_content movable_content::steady_frames --steady-ledger --case=selected_texts"
    # A column of 2,048 rows scrolls a few pixels a frame: no row measures.
    "scrolled-column movable_content movable_content::steady_frames --steady-ledger --case=scrolled_column"
    "field-typing multiline_ime_geometry multiline_ime_geometry::steady_frames --steady-ledger --case=edit"
    "field-pan multiline_ime_geometry multiline_ime_geometry::steady_frames --steady-ledger --case=pan"
    "field-selected multiline_ime_geometry multiline_ime_geometry::steady_frames --steady-ledger --case=pan_selected"
    "field-long-line multiline_ime_geometry multiline_ime_geometry::steady_frames --steady-ledger --case=edit --one-line"
    "field-huge-typing multiline_ime_geometry multiline_ime_geometry::steady_frames --steady-ledger --case=edit --lines=30000"
    "moving-rows movable_content movable_content::steady_frames --steady-ledger --case=moving_rows"
    "type-samples movable_content movable_content::steady_frames --steady-ledger --case=type_samples"
    "movable-children movable_content movable_content::steady_frames --steady-ledger --case=movable_children"
    "equal-closures movable_content movable_content::steady_frames --steady-ledger --case=equal_closures"
    "changed-closures movable_content movable_content::steady_frames --steady-ledger --case=changed_closures"
    "observer-many-states movable_content movable_content::steady_frames --steady-ledger --case=observer_many_states"
    "wrapped-texts-resize movable_content movable_content::steady_frames --steady-ledger --case=wrapped_texts_resize"
    "subcompose-modifiers subcompose_chain subcompose_chain::steady_frames --steady-ledger --case=subcompose_modifiers"
    "subcompose-modifiers-1k subcompose_chain subcompose_chain::steady_frames --steady-ledger --case=subcompose_modifiers --children=1024"
    "subcompose-lazy-rows subcompose_chain subcompose_chain::steady_frames --steady-ledger --case=lazy_rows_bounded"
    "subcompose-wear-scaling-scroll subcompose_chain subcompose_chain::steady_frames --steady-ledger --case=wear_scaling_list_scroll"
    "layout-modifier-chain subcompose_chain subcompose_chain::steady_frames --steady-ledger --case=layout_modifier_chain"
    "layout-resize-settle subcompose_chain subcompose_chain::steady_frames --steady-ledger --case=layout_resize_and_settle"
    "layout-quiet-passes subcompose_chain subcompose_chain::steady_frames --steady-ledger --case=layout_quiet_passes"
    "layout-growing-children subcompose_chain subcompose_chain::steady_frames --steady-ledger --case=layout_growing_children"
    "subcompose-kept-children subcompose_chain subcompose_chain::steady_frames --steady-ledger --case=subcompose_kept_children"
    "subcompose-wide-children subcompose_chain subcompose_chain::steady_frames --steady-ledger --case=subcompose_wide_children"
    "subcompose-measure-toggle subcompose_chain subcompose_chain::steady_frames --steady-ledger --case=subcompose_measure_toggle"
    "subcompose-front-rows subcompose_chain subcompose_chain::steady_frames --steady-ledger --case=subcompose_front_rows"
    "scene-lower-fresh scene_lower scene_lower::steady_frames --steady-ledger"
    "stand-ins stand_ins stand_ins::steady_frames --steady-ledger"
    "stand-in-tiles stand_ins stand_ins::steady_frames --steady-ledger --case=tiles"
    "scene-meshes stand_ins stand_ins::steady_frames --steady-ledger --case=meshes"
    "scene-mesh-grid stand_ins stand_ins::steady_frames --steady-ledger --case=mesh-grid"
)
# The screens of the framebuffer_frame bench that get a row.
readonly FRAMEBUFFER_ROWS=(dashboard falling_rings plain_fills disc_edges moving_bars paths moves scroll wall)
# The layouts whose start gets a row of its own, a layout node.
readonly START_ROWS="wall-t20 wall-t20-a11y wall-t20-present wall-large-text-present"
# The layouts whose counted frames an A/B also runs under callgrind, beside
# the starts of START_ROWS and the framebuffer rows.
readonly INSTRUCTION_ROWS=" wall-t20-a11y wall-t20-present wall-burst-present wall-large-text-present gauntlet-t12 gauntlet-t12-a11y gauntlet-t12-present patchwork-t17 patchwork-t11-present feed feed-dense-present ticker-wide counters-present shadows-grid-present charts article-present paragraphs-present paragraph-present paragraph-burst-present paragraph-short-present words-present words-glow-present labels-present labels-dense-present labels-pressure-present atlas-labels-present atlas-dense-present atlas-pressure-present movable-heavy movable-unordered subcompose-modifiers subcompose-modifiers-1k subcompose-lazy-rows subcompose-wear-scaling-scroll layout-modifier-chain layout-resize-settle layout-quiet-passes layout-growing-children subcompose-kept-children subcompose-wide-children subcompose-measure-toggle subcompose-front-rows wrapped-texts-resize scene-lower-fresh stand-ins stand-in-tiles scene-meshes scene-mesh-grid idle-recycle-frames node-sources node-sources-wide node-sources-after-spill block-churn-2k interleaved-keys single-insert-kept-tail front-part front-eight-parts front-panels reversed-children reversed-rows recycled-parents recycled-parents-2k fresh-nodes-4k measure-readers-4k reader-leaves-4k frame-effects-1k selected-texts field-typing field-pan field-selected field-long-line field-huge-typing moving-rows type-samples movable-children equal-closures changed-closures observer-many-states scrolled-column "
# The layouts whose scene changes in the counted window: nodes come and go,
# texts change and caches fill. The blocks that their window leaves live
# follow the scene's phase (from -101 to +2 a frame on the gauntlet t16 at
# one commit), so the comparison prints that count and leaves it out of the
# verdict. Every other row must leave nothing live.
readonly PHASED_ROWS=" wall-t20-present wall-burst-present wall-large-text-present patchwork-t17 patchwork-t11-present gauntlet-t16 gauntlet-t12 gauntlet-t12-a11y gauntlet-t12-present feed feed-dense-present ticker ticker-wide ticker-present counters-present blurs-present blur-shader-present backdrop-hit-present backdrop-miss-present shadows-present borders-present blurs-64-present blur-shader-64-present backdrop-hit-64-present backdrop-miss-64-present shadows-64-present shadows-grid-present sparklines-present article-present paragraphs-present paragraph-present paragraph-burst-present paragraph-short-present words-present words-glow-present labels-present labels-dense-present labels-pressure-present atlas-labels-present atlas-dense-present atlas-pressure-present "

# What the A/Bs of all lanes on a host share: the lock that lets one fat LTO
# build run at a time, and the measured bases. STEADY_LEDGER_SHARED moves
# them, on the host of --host too, under the same path below the home
# directory: a second directory gives a host a second build slot, with bases
# of its own. FORMAT names the rows that this script writes; a new one
# measures a kept base again.
readonly SHARED="${STEADY_LEDGER_SHARED:-$HOME/hotpath}"
# The bytes --heap-spread moves the heap by: a page, a few pages, and past
# the bits a hash of a small block's address mixes first.
readonly HEAP_SHIFTS="0 4096 12288 65536 1048576"
readonly FORMAT=21
# BUILD names how this script builds a base; a kept base of another is
# built again.
readonly BUILD=4
# Where the builds' debug info and `file!()` place the tree on every side.
readonly SOURCE_ROOT=/src
# The one path where every side builds, under the fat LTO lock.
readonly BUILD_TREE="$SHARED/build/src"
# Where every side's artifacts lie, the bench app's and the workspace's: a side
# compiles the crates that differ from the last side's, and no dependency.
readonly TARGET_APP="$SHARED/base/tree/target-app"
readonly TARGET_WS="$SHARED/base/tree/target-ws"

self="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/$(basename "${BASH_SOURCE[0]}")"

die() {
    echo "steady_ledger: $*" >&2
    exit 2
}

# One measurement process: `--job RUN SIDE KIND ROW [BIN FN ARGS...]`, which
# run_jobs hands to xargs. RUN names the run's directory, SIDE the binaries.
# The process runs its binary from a fresh directory under $SHARED/exe whose
# path has the same length on every run, in that directory, with an
# environment of a fixed PATH and HOME alone: the client's stack holds the
# executable's path and the environment, and strings of another length move
# every stack address, and with them the instructions of the copies and
# hashes that read them. A base's binaries and a head's then count alike for
# the same code.
job() {
    local run=$1 side=$2 kind=$3 row=$4
    shift 4
    local out="$dir/runs/$run/$row"
    mkdir -p "$SHARED/exe"
    exe=$(mktemp -d "$SHARED/exe/XXXXXXXX")
    trap 'rm -rf "$exe"' EXIT
    cd "$exe"
    # A caller's PATH of another length moved the instructions by up to 0.1%.
    local clean=(env -i "PATH=/usr/bin:/bin" "HOME=$HOME") valgrind
    valgrind=$(command -v valgrind)
    local fb=""
    case $kind in fb-*) fb=$(fixed_path "$dir/bin/$side-framebuffer_frame") ;; esac
    local warmup=$WARMUP_FRAMES
    case $PERIOD_ROWS in *" $row "*) warmup=$PERIOD_WARMUP_FRAMES ;; esac
    local window=(--warmup="$warmup" --frames="$COUNTED_FRAMES")
    # Whole stacks, which place each copy or block in its phase, with full
    # source paths, which place a block in its group.
    local dhat=("$valgrind" --tool=dhat --num-callers=500 --read-inline-info=yes --fullpath-after=
        --dhat-out-file="$out.$kind.json")
    local callgrind=("$valgrind" --tool=callgrind --callgrind-out-file="$out.$kind.out")
    if [ -n "${STEADY_LEDGER_HEAP_SHIFT:-}" ]; then
        clean+=("SHIFT=$STEADY_LEDGER_HEAP_SHIFT" "LD_PRELOAD=$SHARED/heap_shift.so")
    fi
    # Mesa's software driver, all that a machine without a GPU has, would spend
    # the run on pixels that no row counts. With this it leaves them out.
    [ -z "${LP_NO_RAST:-}" ] || clean+=("LP_NO_RAST=$LP_NO_RAST")
    case $kind in
    fb-instr)
        "${clean[@]}" SCREEN="$row" PIXELS=rgb565 FRAMES="$COUNTED_FRAMES" "${callgrind[@]}" \
            --zero-before='framebuffer_frame::steady_frames*' "$fb" > "$out.$kind" 2>&1
        return
        ;;
    fb-instr-rgba)
        "${clean[@]}" SCREEN="$row" FRAMES="$COUNTED_FRAMES" "${callgrind[@]}" \
            --zero-before='framebuffer_frame::steady_frames*' "$fb" > "$out.$kind" 2>&1
        return
        ;;
    fb-*)
        "${clean[@]}" SCREEN="$row" PIXELS=rgb565 FRAMES="${kind#fb-}" "${dhat[@]}" --mode=copy --trace-malloc=yes "$fb" 2>&1 |
            ledger trace > "$out.$kind"
        return
        ;;
    esac
    local bin fn=$2
    bin=$(fixed_path "$dir/bin/$side-$1")
    shift 2
    case $kind in
    # Without address randomization: the feed's malloc count follows where
    # the process's blocks land, by one call in 60 frames.
    count) "${clean[@]}" setarch "$(uname -m)" -R "$bin" "${window[@]}" "$@" > "$out.count" 2>&1 ;;
    copy) "${clean[@]}" "${dhat[@]}" --mode=copy "$bin" "${window[@]}" "$@" > "$out.$kind" 2>&1 ;;
    # The same run with no counted frames, for the copies whose stack
    # valgrind cut before it reached the counted frames' function.
    empty) "${clean[@]}" "${dhat[@]}" --mode=copy "$bin" --warmup="$warmup" --frames=0 "$@" > "$out.$kind" 2>&1 ;;
    heap) "${clean[@]}" "${dhat[@]}" "$bin" "${window[@]}" "$@" > "$out.$kind" 2>&1 ;;
    # Instructions from the window's function on, of which the process's
    # exit after it adds a few.
    instr) "${clean[@]}" "${callgrind[@]}" --zero-before="${fn}*" "$bin" "${window[@]}" "$@" \
        > "$out.$kind" 2>&1 ;;
    instr-start) "${clean[@]}" "${callgrind[@]}" --zero-before='steady_frames::start*' "$bin" --warmup=0 --frames=0 "$@" \
        > "$out.$kind" 2>&1 ;;
    *) die "unknown job $kind" ;;
    esac
}

# Links the side's binary BIN into the job's directory under the name it has
# on every side, and prints the link.
fixed_path() {
    local bin=$1 name
    name=${bin##*/}
    name=${name#*-}
    [ -e "$bin" ] || { echo "$bin"; return; }
    ln "$bin" "$exe/$name" 2> /dev/null || cp "$bin" "$exe/$name"
    echo "$exe/$name"
}

# Whether --rows, when given, names ROW.
wanted() {
    [ -z "$rows" ] || [[ " $rows " == *" $1 "* ]]
}

# The names of all rows, a line each.
all_rows() {
    printf '%s\n' "${LAYOUTS[@]%% *}" "${FRAMEBUFFER_ROWS[@]}"
}

# Whether a wanted row runs the binary BIN.
needed() {
    local layout row bin
    if [ "$1" = framebuffer_frame ]; then
        for row in "${FRAMEBUFFER_ROWS[@]}"; do
            ! wanted "$row" || return 0
        done
        return 1
    fi
    for layout in "${LAYOUTS[@]}"; do
        read -r row bin _ <<< "$layout"
        [ "$bin" != "$1" ] || ! wanted "$row" || return 0
    done
    return 1
}

# The job lines of one run of SIDE's binaries into runs/RUN; with a third
# argument, `instructions`, the callgrind runs of an A/B too.
jobs_of() {
    local run=$1 side=$2 instructions=${3:-} layout row bin _ kind
    mkdir -p "$dir/runs/$run"
    : > "$dir/runs/$run/order"
    for layout in "${LAYOUTS[@]}"; do
        read -r row bin _ <<< "$layout"
        wanted "$row" || continue
        [ -x "$dir/bin/$side-$bin" ] || continue
        if [[ " $layout " == *" --present-images="* ]] && ! grep -q "present-images" "$dir/bin/$side-$bin" 2>/dev/null; then
            continue
        fi
        # The compiler can turn a short case name into separate comparisons.
        # An older tree can also support a case before it has a row for it.
        if [[ $layout =~ [[:space:]]--(scenario|case)=([^[:space:]]+) ]]; then
            grep -Fxq -- "$bin --${BASH_REMATCH[1]}=${BASH_REMATCH[2]}" "$dir/bin/$side.options" 2>/dev/null ||
                LC_ALL=C grep -Fq -- "${BASH_REMATCH[2]}" "$dir/bin/$side-$bin" 2>/dev/null ||
                continue
        fi
        echo "$row" >> "$dir/runs/$run/order"
        # The longest jobs first, so that they do not end the run alone.
        if [[ " $START_ROWS " == *" $row "* ]]; then
            echo "$run $side heap $layout"
            [ -z "$instructions" ] || echo "$run $side instr-start $layout"
        fi
        if [ -n "$instructions" ] && [[ $INSTRUCTION_ROWS == *" $row "* ]]; then
            echo "$run $side instr $layout"
        fi
        for kind in copy empty count; do
            echo "$run $side $kind $layout"
        done
    done
    for row in "${FRAMEBUFFER_ROWS[@]}"; do
        wanted "$row" || continue
        # A base built before its bench had the screen, whose module has the
        # row's name.
        grep -q "$row" "$dir/bin/$side-framebuffer_frame" 2> /dev/null || continue
        echo "$row" >> "$dir/runs/$run/order"
        [ -z "$instructions" ] || printf '%s\n' "$run $side fb-instr $row" "$run $side fb-instr-rgba $row"
        echo "$run $side fb-0 $row"
        echo "$run $side fb-$COUNTED_FRAMES $row"
    done
}

# Runs the job lines on stdin, as many at once as the host has cores, under
# the host's shared lock. Valgrind counts instructions, blocks and bytes, which
# a build beside it does not change. Outside CI the lock runs the jobs at the
# lowest priority, so they take no time from a CI job.
run_jobs() {
    command -v valgrind > /dev/null || die "valgrind 3.15 or newer is needed (DHAT's copy mode)"
    "$lock" --shared xargs -P "$(nproc)" -L 1 "$self" --dir "$dir" --job
}

ledger() {
    python3 "$tools/steady_ledger.py" "$@"
}

rows_of() {
    ledger rows "$dir/runs/$1" "$COUNTED_FRAMES" "$START_ROWS" "$tools/steady_ledger_groups.txt" "$SOURCE_ROOT"
}

# Runs a command under the lock FILE, one at a time on the host. Takes the host
# shared lock before FILE so this script never inverts the lock order of CI
# jobs that already hold the host shared lock when they invoke
# steady_ledger.sh (which otherwise deadlocks beside a queued --exclusive
# turnstile waiter). flock closes the lock in the command, so that no daemon
# that the command starts keeps it. A host without flock(1) (macOS) runs it
# without FILE.
alone() {
    local file=$1
    shift
    local run=("$@")
    if command -v flock > /dev/null; then
        mkdir -p "${file%/*}"
        run=(flock -o "$file" "${run[@]}")
    fi
    if [ -n "$lock" ] && [ -x "$lock" ]; then
        "$lock" --shared "${run[@]}"
    else
        "${run[@]}"
    fi
}

# Runs a command that makes a fat LTO build under SHARED/fatlto.lock. Once it
# holds that lock, a second call of the host's lock gives it the CPU share of a
# command behind which others wait.
fatlto() {
    if [ -n "${STEADY_LEDGER_FATLTO:-}" ]; then
        "$@"
        return
    fi
    local -x CRANPOSE_WORKER_FIRST=1
    local run=("$@")
    if [ -n "$lock" ] && [ -x "$lock" ]; then
        run=("$lock" --shared "$@")
    fi
    alone "$SHARED/fatlto.lock" env STEADY_LEDGER_FATLTO=held "${run[@]}"
}

# Builds the binary NAME with a cargo command in BUILD_TREE, the artifacts in
# TARGET, and keeps it as bin/SIDE-NAME.
build_bin() {
    local side=$1 name=$2 target=$3
    shift 3
    needed "$name" || return 0
    local json="$dir/build-$side-$name.json" exe
    (cd "$BUILD_TREE" && CARGO_TARGET_DIR="$target" "$@" --message-format=json-render-diagnostics) > "$json"
    exe=$(grep "\"name\":\"$name\"" "$json" |
        grep -o '"executable":"[^"]*"' | tail -1 | cut -d'"' -f4)
    [ -n "$exe" ] || die "the build of $name named no executable"
    cp "$exe" "$dir/bin/$side-$name"
}

# Builds the binaries of the tree at src as bin/SIDE-*, with line tables, so
# that DHAT names the start's sites. The bench app builds beside the workspace's
# benches, as each fat LTO link is one thread for most of its time.
# The caller holds the fat LTO lock (fatlto) from the first build to the last:
# the tree of another side in between would compile this side's crates again.
build() {
    local side=$1 app benches status=0
    mkdir -p "$dir/bin" "$BUILD_TREE"
    # A bench that this tree does not have would else run from an earlier build.
    rm -f -- "$dir/bin/$side-"*
    [ "$src" = "$BUILD_TREE" ] || rsync -rlpc --delete --exclude /target/ "$src/" "$BUILD_TREE/"
    export CARGO_PROFILE_RELEASE_DEBUG=line-tables-only CARGO_PROFILE_RELEASE_STRIP=none
    # Every side builds in BUILD_TREE: cargo hashes the absolute path of the
    # bench app's path dependencies into their crate ids, and so into every
    # symbol and type id, and `file!()` names it. A base and a head of the
    # same code then build alike.
    export RUSTFLAGS="--remap-path-prefix=$BUILD_TREE=$SOURCE_ROOT"
    export CARGO_PROFILE_BENCH_DEBUG=line-tables-only CARGO_PROFILE_BENCH_STRIP=none
    # Two first calls of a fresh rustup would both install the toolchain.
    (cd "$BUILD_TREE" && cargo --version) >&2
    build_bin "$side" steady_frames "$TARGET_APP" \
        cargo build --release --manifest-path benchmarks/compose-vs-cranpose/cranpose-app/Cargo.toml \
        --example steady_frames &
    app=$!
    build_benches "$side" &
    benches=$!
    # Both have ended before the lock goes to the next side, also when one fails.
    wait "$app" || status=$?
    wait "$benches" || status=$?
    [ "$status" -eq 0 ] || exit "$status"
    # The measuring host has only bin/. Keep each revision's options beside
    # its binaries so the head cannot give an older base a new case.
    if [ -f "$BUILD_TREE/scripts/perf/steady_ledger.sh" ]; then
        awk '/^[[:space:]]*"/ {
            for (i = 4; i <= NF; i++) {
                if ($i ~ /^--(case|scenario)=/) {
                    sub(/"$/, "", $i)
                    print $2, $i
                }
            }
        }' "$BUILD_TREE/scripts/perf/steady_ledger.sh"
    fi > "$dir/bin/$side.options"
}

# Builds the benches of the workspace as bin/SIDE-*.
build_benches() {
    local side=$1 bench
    # A tree whose cranpose-core has a fixed hash seed builds the benches
    # with it, as the bench app's manifest does, so that their counts repeat.
    local seed=()
    if grep -q '^fixed-hash-seed' "$src/crates/cranpose-core/Cargo.toml"; then
        seed=(--features cranpose-core/fixed-hash-seed)
    fi
    build_bin "$side" framebuffer_frame "$TARGET_WS" \
        cargo bench -p cranpose --no-default-features --features framebuffer,embedded-default-font \
        "${seed[@]}" --bench framebuffer_frame --no-run
    for bench in movable_content subcompose_chain scene_lower multiline_ime_geometry; do
        [ -f "$src/crates/cranpose-app-shell/benches/$bench.rs" ] || continue
        build_bin "$side" "$bench" "$TARGET_WS" \
            cargo bench -p cranpose-app-shell "${seed[@]}" --bench "$bench" --no-run
    done
    [ -f "$src/crates/cranpose-render/wgpu/benches/stand_ins.rs" ] || return 0
    build_bin "$side" stand_ins "$TARGET_WS" \
        cargo bench -p cranpose-render-wgpu "${seed[@]}" --bench stand_ins --no-run
}

# Builds the tree at src as SIDE's binaries in dir, under the fat LTO lock.
build_alone() {
    fatlto "$self" --dir "$dir" --rows "$rows" --build-side "$1" "$src"
}

# Puts the tree of TAR at AREA/src, keeping the times of files whose content
# did not change, so that each build there is incremental; src and lock then
# point there.
unpack() {
    local tar=$1 area=$2
    [ -f "$tar" ] || die "no tree to build at $tar"
    if [ -d "$area/unpack" ]; then
        rm -r -- "$area/unpack"
    fi
    mkdir -p "$area/unpack" "$area/src"
    tar -x -m -C "$area/unpack" -f "$tar"
    rsync -rlpc --delete --exclude /target/ "$area/unpack/" "$area/src/"
    [ -f "$area/src/benchmarks/compose-vs-cranpose/cranpose-app/examples/steady_frames.rs" ] ||
        die "$tar holds no steady_frames example: both sides of an A/B need it"
    use_tree "$area/src"
}

use_tree() {
    src=$1
    lock="$src/scripts/ci/with_host_lock.sh"
}

# The base's directory on this host: its binaries, runs and rows.
base_dir() {
    echo "$SHARED/base/$1"
}

# Finds with_host_lock.sh before the base tree is unpacked, so ensure_base
# takes the host shared lock before fatlto.lock even on a fresh remote host.
ensure_lock() {
    local tar=$1
    [ -n "$lock" ] && [ -x "$lock" ] && return 0
    if [ -x "$SHARED/base/tree/src/scripts/ci/with_host_lock.sh" ]; then
        lock="$SHARED/base/tree/src/scripts/ci/with_host_lock.sh"
        return 0
    fi
    if [ -f "$tar" ] && tar -tf "$tar" scripts/ci/with_host_lock.sh > /dev/null 2>&1; then
        mkdir -p "$dir/lock"
        tar -x -C "$dir/lock" -f "$tar" scripts/ci scripts/dev_build_common.sh
        lock="$dir/lock/scripts/ci/with_host_lock.sh"
    fi
}

# Builds and measures the base SHA from TAR, unless a lane did so before;
# leaves dir at the base's directory. All bases build in one tree, with the
# fat LTO lock held from the unpack to the last build (--build-base). One lane
# measures it under the base's own lock (--measure-base); the others wait there
# for its rows.
ensure_base() {
    local tar=$1 sha=$2
    dir=$(base_dir "$sha")
    mkdir -p "$dir"
    if [ "$(cat "$dir/bin/built" 2> /dev/null)" != "$BUILD" ]; then
        ensure_lock "$tar"
        fatlto "$self" --dir "$dir" --build-base "$tar"
    fi
    use_tree "$SHARED/base/tree/src"
    if [ ! -f "$dir/rows.$FORMAT.txt" ]; then
        alone "$dir/measure.lock" "$self" --dir "$dir" --measure-base
    fi
}

# Measures the base in dir. The runs go into a directory of their own, which
# becomes runs/base when every row is there, so a run that dies leaves no
# output that a later one reads. A killed run leaves its directory behind; the
# lock says that nobody writes there any more.
measure_base() {
    rm -rf -- "$dir"/runs/base "$dir"/runs/base.*
    mkdir -p "$dir/runs"
    base_run=$(mktemp -d "$dir/runs/base.XXXXXX")
    trap 'rm -rf -- "$base_run"' EXIT
    local name=${base_run##*/}
    jobs_of "$name" base instructions | run_jobs
    rows_of "$name" > "$base_run/rows"
    mv "$base_run/rows" "$dir/rows.$FORMAT.txt"
    mv "$base_run" "$dir/runs/base"
}

# An A/B on this host: the base from BASE_TAR (or as kept), HEAD_TAR built
# in dir, the difference a row.
ab_tars() {
    local base_tar=$1 head_tar=$2 base_sha=$3 lane=$dir base
    ensure_base "$base_tar" "$base_sha"
    base=$dir
    dir=$lane
    unpack "$head_tar" "$dir"
    build_alone head
    jobs_of head head instructions | run_jobs
    rows_of head > "$dir/rows-head.txt"
    print_ab "$base/rows.$FORMAT.txt" "$dir/rows-head.txt" "$base/runs/base"
}

# The table of an A/B from the rows of the base and of the head, and the
# functions behind each change of the instructions from the base's run in the
# third argument and the head's.
print_ab() {
    echo "steady ledger A/B: a steady frame ($COUNTED_FRAMES after $WARMUP_FRAMES, after $PERIOD_WARMUP_FRAMES on the radius rows); the starts of $START_ROWS a layout node"
    ledger diff "$tools/steady_ledger_budget.txt" "$tools/steady_ledger_groups.txt" "$1" "$2"
    [ -z "$rows" ] || echo "left out by --rows: $(all_rows | while read -r row; do wanted "$row" || echo "$row"; done | xargs)"
    ledger functions "$3" "$dir/runs/head" "$COUNTED_FRAMES" "$START_ROWS"
}

# Builds the tree of TAR as SIDE, in BUILD_TREE itself, on a machine that builds
# nothing else.
build_one() {
    unpack "$2" "$SHARED/build"
    build "$1"
}

# Measures the two sides of bin on this machine and prints their difference.
ab_built() {
    { jobs_of base base instructions && jobs_of head head instructions; } | run_jobs >&2
    rows_of base > "$dir/rows-base.txt"
    rows_of head > "$dir/rows-head.txt"
    print_ab "$dir/rows-base.txt" "$dir/rows-head.txt" "$dir/runs/base"
}

# The script, its arithmetic, its groups and its budget lie in one directory,
# which --host copies whole.
tools=$(dirname "$self")
readonly TOOL_FILES=(steady_ledger.sh steady_ledger.py steady_ledger_groups.txt steady_ledger_budget.txt)
root=""
src=""
lock=""
dir=""
host=""
size=""
rows=""
repeats=0
mode=check
args=()
while [ $# -gt 0 ]; do
    case $1 in
    --dir) dir=$2; shift 2 ;;
    --host) host=$2; shift 2 ;;
    --size) size=$2; shift 2 ;;
    --rows) rows=$2; shift 2 ;;
    --repeats) mode=repeats; repeats=$2; shift 2 ;;
    --heap-spread) mode=heap-spread; shift ;;
    --ab) mode=ab; args=("$2" "$3"); shift 3 ;;
    --base) mode=base; args=("$2"); shift 2 ;;
    --ab-tars) mode="ab-tars"; args=("$2" "$3" "$4"); shift 4 ;;
    --base-tar) mode="base-tar"; args=("$2" "$3"); shift 3 ;;
    --build-base) mode="build-base"; args=("$2"); shift 2 ;;
    --build-side) mode="build-side"; args=("$2" "$3"); shift 3 ;;
    --measure-base) mode="measure-base"; shift ;;
    --build-one) mode="build-one"; args=("$2" "$3"); shift 3 ;;
    --ab-built) mode="ab-built"; shift ;;
    --compare) mode=compare; args=("$2" "$3" "$4"); shift 4 ;;
    --lower) mode=lower; budget=$2; shift 2; args=("$@"); break ;;
    --job) mode=job; shift; args=("$@"); break ;;
    *) die "unknown argument $1 (see the head of $self)" ;;
    esac
done

if [ -n "$rows" ]; then
    case $mode in ab | ab-tars | build-side | build-one | ab-built | repeats) ;; *) die "--rows goes with an A/B or --repeats" ;; esac
    for row in $rows; do
        [[ " $(all_rows | xargs) " == *" $row "* ]] || die "no row $row; the rows: $(all_rows | xargs)"
    done
fi

case $mode in
compare) ledger compare "${args[@]}" "$PHASED_ROWS"; exit ;;
lower) ledger lower "$budget" "$PHASED_ROWS" "${args[@]}"; exit ;;
job) job "${args[@]}"; exit ;;
build-base)
    # Under the fat LTO lock; a lane can have built this base while this one
    # waited for it.
    [ "$(cat "$dir/bin/built" 2> /dev/null)" = "$BUILD" ] && exit 0
    unpack "${args[0]}" "$SHARED/base/tree"
    build base
    echo "$BUILD" > "$dir/bin/built"
    exit
    ;;
build-side)
    # Under the fat LTO lock.
    use_tree "${args[1]}"
    build "${args[0]}"
    exit
    ;;
measure-base)
    # Under the base's lock; a lane can have measured this base while this one
    # waited for it.
    [ ! -f "$dir/rows.$FORMAT.txt" ] || exit 0
    use_tree "$SHARED/base/tree/src"
    measure_base
    exit
    ;;
esac

tmp=""
size_pid=""
# Removes the archives of --host and stops the code size A/B when the ledger
# ends before it.
cleanup() {
    if [ -n "$size_pid" ] && kill -0 "$size_pid" 2> /dev/null; then
        disown "$size_pid"
        kill -- "-$size_pid" 2> /dev/null || true
    fi
    if [ -n "$tmp" ]; then
        rm -r -- "$tmp"
    fi
}
trap cleanup EXIT

# The top of the repository around the current directory, else around this
# script: `git archive` in a subdirectory archives only that subdirectory.
repository_root() {
    local top
    top=$(git rev-parse --show-toplevel 2> /dev/null || git -C "$tools" rev-parse --show-toplevel 2> /dev/null) ||
        die "no git repository around $(pwd) or $tools"
    cd "$top" && pwd -P
}

case $mode in
ab | base | check | repeats | heap-spread | ab-built)
    root=$(repository_root)
    use_tree "$root"
    ;;
esac

case $mode in
ab | base)
    base_sha=$(git -C "$root" rev-parse "${args[0]}^{commit}")
    [ "$mode" = base ] || head_sha=$(git -C "$root" rev-parse "${args[1]}^{commit}")
    tmp=$(mktemp -d)
    if [ "$mode" = ab ] && [ -n "$size" ]; then
        # Its own process group, which cleanup stops with all its builds.
        set -m
        "$size" "$base_sha" "$head_sha" > "$tmp/size.log" 2>&1 &
        size_pid=$!
        set +m
    fi
    ;;
esac

# The trees that an A/B sends: the base only when the host has not measured
# it yet ("-" otherwise), at BASE_TAR and HEAD_TAR.
archive() {
    local kept=$1 into=$2
    BASE_TAR=-
    if ! $kept; then
        archive_commit "$base_sha" "$into/base.tar"
        BASE_TAR=$into/base.tar
    fi
    if [ "$mode" = ab ]; then
        archive_commit "$head_sha" "$into/head.tar"
        HEAD_TAR=$into/head.tar
    fi
}

# Archives the tree of commit SHA at OUT; a tree with no Cargo.toml at its
# top is no Cranpose tree.
archive_commit() {
    git -C "$root" archive "$1" > "$2"
    tar -tf "$2" Cargo.toml > /dev/null 2>&1 ||
        die "the archive of $1 from $root holds no Cargo.toml at its top"
}

if [ -n "$host" ]; then
    case $mode in ab | base) ;; *) die "--host runs an A/B or a base: give --ab BASE HEAD or --base BASE" ;; esac
    dir=${dir:-steady-ledger}
    ssh "$host" "mkdir -p '$dir'"
    kept=false
    # The shared directory on the host: the same path below its home
    # directory, which the host's shell names, or the same path outside one.
    case $SHARED in
    "$HOME"/*) shared_on_host="\$HOME/${SHARED#"$HOME"/}" ;;
    *) shared_on_host=$SHARED ;;
    esac
    if ssh "$host" "test -f \"$shared_on_host/base/$base_sha/rows.$FORMAT.txt\""; then
        kept=true
    fi
    archive "$kept" "$tmp"
    send=("${TOOL_FILES[@]/#/$tools/}")
    [ "$BASE_TAR" = - ] || send+=("$BASE_TAR")
    [ "$mode" = base ] || send+=("$HEAD_TAR")
    scp -q "${send[@]}" "$host:$dir/"
    remote_base=-
    [ "$BASE_TAR" = - ] || remote_base="$dir/base.tar"
    if [ "$mode" = ab ]; then
        remote=(--ab-tars "$remote_base" "$dir/head.tar" "$base_sha")
    else
        remote=(--base-tar "$remote_base" "$base_sha")
    fi
    # At a low priority, as the host can be a desktop in use.
    ssh "$host" "STEADY_LEDGER_SHARED=\"$shared_on_host\" nice -n 10 bash '$dir/steady_ledger.sh' --dir '$dir' --rows '$rows' ${remote[*]}"
else
    dir=${dir:-$root/target/steady-ledger}
    mkdir -p "$dir"
    dir=$(cd "$dir" && pwd -P)
    case $mode in
    ab | base)
        kept=false
        [ ! -f "$(base_dir "$base_sha")/rows.$FORMAT.txt" ] || kept=true
        archive "$kept" "$dir"
        if [ "$mode" = ab ]; then
            ab_tars "$BASE_TAR" "$HEAD_TAR" "$base_sha"
        else
            ensure_base "$BASE_TAR" "$base_sha"
            echo "steady ledger base $base_sha: $dir/rows.$FORMAT.txt"
        fi
        ;;
    ab-tars)
        ab_tars "${args[0]}" "${args[1]}" "${args[2]}"
        ;;
    build-one)
        build_one "${args[0]}" "${args[1]}"
        ;;
    ab-built)
        ab_built
        ;;
    base-tar)
        ensure_base "${args[0]}" "${args[1]}"
        echo "steady ledger base ${args[1]}: $dir/rows.$FORMAT.txt"
        ;;
    repeats)
        build_alone main
        files=()
        for index in $(seq 1 "$repeats"); do
            jobs_of "main.$index" main | run_jobs
            rows_of "main.$index" > "$dir/rows-$index.txt"
            files+=("$dir/rows-$index.txt")
        done
        echo "# row             metric                    budget     spread   ($repeats runs)"
        ledger spread "${files[@]}"
        ;;
    heap-spread)
        build_alone main
        cc -shared -fPIC -O2 -o "$SHARED/heap_shift.so" "$tools/heap_shift.c"
        files=()
        for shift in $HEAP_SHIFTS; do
            # The callgrind runs, and the start row's count for its nodes.
            jobs_of "shift.$shift" main instructions |
                awk -v starts=" $START_ROWS " '$3 ~ /^(instr|instr-start|fb-instr|fb-instr-rgba)$/ ||
                    ($3 == "count" && index(starts, " " $4 " "))' |
                STEADY_LEDGER_HEAP_SHIFT=$shift run_jobs
            ledger instructions "$dir/runs/shift.$shift" "$COUNTED_FRAMES" "$START_ROWS" > "$dir/rows-shift-$shift.txt"
            files+=("$dir/rows-shift-$shift.txt")
        done
        echo "# row             metric                    budget     spread   (heap shifts $HEAP_SHIFTS)"
        ledger spread "${files[@]}"
        ;;
    check)
        budget=$tools/steady_ledger_budget.txt
        build_alone main
        jobs_of main.1 main | run_jobs
        rows_of main.1 > "$dir/rows.txt"
        # One event in the counted frames raises a row once: a presenting row
        # makes a buffer more where a busy host shows a frame late. A change
        # raises the row in every run.
        for again in 2 3; do
            rows=$(ledger risen "$dir/rows.txt" "$budget" "$PHASED_ROWS" "$START_ROWS")
            [ -n "$rows" ] || break
            echo "above their budgets, so counted again: $rows"
            jobs_of "main.$again" main | run_jobs
            rows_of "main.$again" > "$dir/rows-again.txt"
            ledger quietest "$dir/rows.txt" "$dir/rows-again.txt" > "$dir/rows-quietest.txt"
            mv "$dir/rows-quietest.txt" "$dir/rows.txt"
        done
        echo "steady ledger: a steady frame ($COUNTED_FRAMES after $WARMUP_FRAMES, after $PERIOD_WARMUP_FRAMES on the radius rows); the starts of $START_ROWS a layout node"
        ledger compare "$dir/rows.txt" "$budget" "$tools/steady_ledger_groups.txt" \
            "$PHASED_ROWS"
        ;;
    esac
fi

if [ -n "$size_pid" ]; then
    wait "$size_pid" || true
    size_pid=""
    echo "code size ($size):"
    grep -E '^(wasm|android|armv7):' "$tmp/size.log" || cat "$tmp/size.log"
fi
