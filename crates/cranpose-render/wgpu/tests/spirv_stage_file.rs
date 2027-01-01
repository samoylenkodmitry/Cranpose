// The file of folded Vulkan stages: which stages a launch takes from it and
// which ones it leaves there for the next.

use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    time::Duration,
};

use cranpose_render_common::graph::LayerNode;
use cranpose_render_wgpu::{
    pipeline_disk_cache::{QuietClock, driver_guards_buffer_reads},
    shader_stages_folded, spirv_cache_hits,
};
use cranpose_ui_graphics::{Brush, Color, CornerRadii, DrawPrimitive, Rect, Stroke};

use crate::{
    pipeline_cache_lifecycle::CacheFiles,
    second_start_invariance::{built_in_shape_and_blur_scene, device_with_driver_cache},
    support,
};

const SIZE: (u32, u32) = (340, 280);
const HEADER_LEN: usize = 24;
const STAGE_HEAD_LEN: usize = 41;
const MAX_STAGES: usize = 256;
const HELD_FOLDER_REFUSALS: u64 = 7;

// A rounded card with a gradient, which the other scene of these tests lacks,
// beside shapes that it has.
fn page() -> LayerNode {
    let rect = |x, width| Rect {
        x,
        y: 12.0,
        width,
        height: 40.0,
    };
    support::page_graph(
        SIZE.0,
        SIZE.1,
        vec![
            support::solid_rect(rect(4.0, 24.0), Color(0.9, 0.3, 0.1, 1.0)),
            support::draw_node(
                DrawPrimitive::RoundRect {
                    rect: rect(34.0, 24.0),
                    brush: Brush::horizontal_gradient(
                        vec![Color(0.2, 0.5, 0.9, 0.5), Color(0.9, 0.4, 0.1, 0.5)],
                        34.0,
                        58.0,
                    ),
                    radii: CornerRadii::uniform(8.0),
                    stroke: None,
                },
                None,
            ),
            support::draw_node(
                DrawPrimitive::Rect {
                    rect: rect(66.0, 24.0),
                    brush: Brush::solid(Color(0.2, 0.5, 0.9, 1.0)),
                    stroke: Some(Stroke::new(3.0)),
                },
                None,
            ),
        ],
    )
}

struct Launch {
    folded: u64,
    hits: u64,
    pixels: Vec<u8>,
}

fn keeps_stages() -> bool {
    let device = device_with_driver_cache("stage-file-probe");
    device.device().adapter_info().backend == wgpu::Backend::Vulkan
        && device
            .device()
            .features()
            .contains(wgpu::Features::PASSTHROUGH_SHADERS)
}

// Draws `scene` in a process of its own as far as the caches can tell: on a
// new device, which reads the files and writes them as it goes.
fn launch(scene: &LayerNode) -> Launch {
    launch_until(scene, || {})
}

fn launch_until(scene: &LayerNode, before_exit: impl FnOnce()) -> Launch {
    let device = device_with_driver_cache("stage-file");
    let (folded, hits) = (shader_stages_folded(), spirv_cache_hits());
    let mut renderer = support::LockedRenderer::on_device_compiling_in_background(&device);
    let frame = support::capture_graph_settled(&mut renderer, scene, SIZE.0, SIZE.1);
    // The builds that the launch before recorded go on behind a settled frame.
    assert!(
        renderer.wait_for_background_pipelines(Duration::from_secs(30)),
        "the pipelines never landed"
    );
    before_exit();
    drop(renderer);
    drop(device);
    Launch {
        folded: shader_stages_folded() - folded,
        hits: spirv_cache_hits() - hits,
        pixels: frame.pixels,
    }
}

fn stage_file(pipelines: &Path) -> PathBuf {
    pipelines.with_extension("spv.bin")
}

// Holds the folder of a cache file as another process does that writes there.
fn lock_folder_of(file: &Path) -> File {
    let folder = File::open(file.parent().expect("a folder")).expect("the folder");
    folder.lock().expect("lock the folder");
    folder
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

fn number(bytes: &[u8], at: usize) -> usize {
    let number = u64::from_le_bytes(*bytes[at..].first_chunk().expect("a number"));
    usize::try_from(number).expect("a length")
}

// The stages of a file, each as the bytes that hold it.
fn stages_of(path: &Path) -> Vec<Vec<u8>> {
    let file = fs::read(path).expect("the stage file");
    let mut rest = &file[HEADER_LEN..];
    let mut stages = Vec::new();
    while !rest.is_empty() {
        let len = STAGE_HEAD_LEN + number(rest, 24) + number(rest, 32);
        let (stage, behind) = rest.split_at(len);
        stages.push(stage.to_vec());
        rest = behind;
    }
    stages
}

// Replaces the stages of the file at `path`, under its header.
fn write_stages(path: &Path, stages: &[Vec<u8>]) {
    let mut file = fs::read(path).expect("the stage file");
    file.truncate(HEADER_LEN);
    file.extend(stages.iter().flatten());
    let checksum = fnv1a(&file[HEADER_LEN..]);
    file[16..HEADER_LEN].copy_from_slice(&checksum.to_le_bytes());
    fs::write(path, file).expect("write the stage file");
}

// Whether the code of a stage asks for the length of a table (`OpArrayLength`),
// as the clamp of an index does.
fn measures_a_table(stage: &[u8]) -> bool {
    const HEADER_WORDS: usize = 5;
    const ARRAY_LENGTH: u32 = 68;
    let code = &stage[STAGE_HEAD_LEN + number(stage, 24)..];
    let words: Vec<u32> = code
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&word| u32::from_le_bytes(word))
        .collect();
    let mut rest = &words[HEADER_WORDS..];
    while let Some(&first) = rest.first() {
        if first & 0xffff == ARRAY_LENGTH {
            return true;
        }
        rest = &rest[(first >> 16) as usize..];
    }
    false
}

// On the Adreno 702 of the Pixel Watch 3 a clamped index gave shapes the
// placements of others.
#[test]
fn a_stage_clamps_no_index_where_the_driver_guards_the_reads() {
    let _lock = support::gpu_test_lock();
    if !keeps_stages() {
        return;
    }
    let files = CacheFiles::new();
    let file = stage_file(&files.select("bounds.bin"));
    launch(&page());
    let stages = stages_of(&file);
    assert!(!stages.is_empty(), "the launch left no stage");
    let measured = stages.iter().any(|stage| measures_a_table(stage));
    let device = device_with_driver_cache("stage-file-bounds");
    assert_eq!(measured, !driver_guards_buffer_reads(device.device()));
}

#[test]
fn a_stage_of_another_binding_layout_is_folded_again() {
    let _lock = support::gpu_test_lock();
    if !keeps_stages() {
        return;
    }
    let files = CacheFiles::new();
    let file = stage_file(&files.select("layout.bin"));
    let first = launch(&page());
    assert_eq!(
        launch(&page()).folded,
        0,
        "the next launch takes the stages"
    );

    let mut stages = stages_of(&file);
    for stage in &mut stages {
        stage[16] ^= 1;
    }
    write_stages(&file, &stages);
    let relaid = launch(&page());
    assert_eq!(relaid.hits, 0, "a stage of another layout was taken");
    assert!(relaid.folded > 0, "no stage was folded for its layout");
    support::assert_same_bytes("the relaunch", SIZE.0, &relaid.pixels, &first.pixels);
}

#[test]
fn stages_that_no_launch_uses_make_room_for_new_ones() {
    let _lock = support::gpu_test_lock();
    if !keeps_stages() {
        return;
    }
    let files = CacheFiles::new();
    let file = stage_file(&files.select("full.bin"));
    launch(&page());
    let small = stages_of(&file)
        .into_iter()
        .min_by_key(Vec::len)
        .expect("a stage");
    let unused: Vec<_> = (0..MAX_STAGES)
        .map(|index| {
            let mut stage = small.clone();
            stage[..8].copy_from_slice(&(index as u64).to_le_bytes());
            stage
        })
        .collect();
    write_stages(&file, &unused);

    assert!(
        launch(&page()).folded > 0,
        "the file holds none of the page"
    );
    assert_eq!(stages_of(&file).len(), MAX_STAGES, "the file is not full");
    assert_eq!(launch(&page()).folded, 0, "the new stages found no room");
}

#[test]
fn a_stage_file_past_its_limit_is_left_unread() {
    let _lock = support::gpu_test_lock();
    if !keeps_stages() {
        return;
    }
    let files = CacheFiles::new();
    let file = stage_file(&files.select("large.bin"));
    launch(&page());
    let mut stages = stages_of(&file);
    for index in 0..3u64 {
        let mut stage = stages[0].clone();
        let code = STAGE_HEAD_LEN + number(&stage, 24);
        stage[..8].copy_from_slice(&index.to_le_bytes());
        stage.resize(code + 1024 * 1024, 0);
        stage[32..40].copy_from_slice(&(1024 * 1024u64).to_le_bytes());
        stages.push(stage);
    }
    write_stages(&file, &stages);

    assert_eq!(launch(&page()).hits, 0, "the launch read the whole file");
    let len = fs::metadata(&file).expect("the stage file").len();
    assert!(len < 1024 * 1024, "the launch left {len} B");
}

// Another process that adds its stages to the file holds the folder meanwhile.
// A launch leaves the file alone until then and adds its own stages after.
#[test]
fn two_processes_keep_the_stages_of_both() {
    let _lock = support::gpu_test_lock();
    if !keeps_stages() {
        return;
    }
    let files = CacheFiles::new();
    let theirs = stage_file(&files.select("theirs.bin"));
    launch(&built_in_shape_and_blur_scene());
    let shared = stage_file(&files.select("shared.bin"));

    let clock = QuietClock::install();
    let folder = lock_folder_of(&shared);
    launch_until(&page(), || {
        let (revision, _) = clock.wait_until_settled_quiet_wait();
        clock.expire(revision);
        clock.wait_until_refused(1);
        fs::rename(&theirs, &shared).expect("put the other process's file in place");
        drop(folder);
        clock.expire(revision);
        clock.wait_until_persisted(revision);
    });
    drop(clock);

    assert_eq!(launch(&page()).folded, 0, "this launch's stages are lost");
    let theirs = launch(&built_in_shape_and_blur_scene());
    assert_eq!(theirs.folded, 0, "the other process's stages are lost");
}

// The system can freeze a process while it holds the folder. That process
// writes nothing, so the launch keeps its stages after a few tries.
#[test]
fn a_launch_writes_to_a_folder_that_stays_held() {
    let _lock = support::gpu_test_lock();
    if !keeps_stages() {
        return;
    }
    let clock = QuietClock::install();
    let files = CacheFiles::new();
    let _folder = lock_folder_of(&files.select("held.bin"));
    launch_until(&page(), || {
        let (revision, _) = clock.wait_until_settled_quiet_wait();
        for refused in 1..=HELD_FOLDER_REFUSALS {
            clock.expire(revision);
            clock.wait_until_refused(refused);
        }
        assert_eq!(clock.persisted_count(), 0, "the launch waited for nobody");
        clock.expire(revision);
        clock.wait_until_persisted(revision);
    });
    assert_eq!(launch(&page()).folded, 0, "the stages are lost");
}
