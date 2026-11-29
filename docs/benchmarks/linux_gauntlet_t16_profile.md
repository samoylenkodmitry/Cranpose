# Linux Gauntlet Tier 16 CPU Profile (`samarch-1`, Intel Core i5-12400)

Profile explaining why Cranpose runs near 62–64 fps on the 200 Hz Linux display in the Gauntlet tier 16 run (`runs/2026-11-29-frameworks-b4780d118-...-Linux.json`), tracked in [GitHub issue #2247](https://github.com/samoylenkodmitry/Cranpose/issues/2247).

## Environment and measured commit

- **Machine**: `samarch-1` — 12th Gen Intel Core i5-12400, Intel UHD Graphics 730 (ADL-S GT1), Linux, DP-1 `1920 × 1080` at `200 Hz`
- **Window**: `1280 × 820` at scale 1 (`--density=1.0`), `15,606` layout nodes
- **Measured revision**: `b7054bdf3` (framework crates identical to `main` `b311be024`; PR #2554 changed `cranpose-render-wgpu` between the `2026-11-29` published run `b4780d118` and `b311be024`, while layout, scene-builder, and recomposition were unchanged)

## Scope of each measurement

1. **In-app stage telemetry (`CRANPOSE_FRAME_STAGE_TELEMETRY_MS=0`)**: measures only `dispatch + layout + scene_update` inside `AppShell::update` across 73 steady frames on `DISPLAY=:0`. It **excludes** first-frame recomposition (`first_screen` below) and outer frame / wgpu packet collection, upload, and swapchain present work.
2. **CPU-only `first_screen` example (`--scenario=gauntlet --tier=16 --density=1.0`)**: measures first-screen build and 10 steady CPU-only frames without GPU submission.
3. **Callgrind steady profile (`steady_frames --scenario=gauntlet --tier=16 --density=1.0 --warmup=20 --frames=20`)**: measures 20 steady CPU-only frames (including recomposition, layout, scene update, and `build_frame_packet_inner`), excluding GPU driver submit and present.
4. **GPU statistics (`CRANPOSE_GPU_STATS=1`)**: records draw calls, vertex/upload volume, layer cache, and glyph atlas hit rates on Intel UHD 730.

## Results

### 1. Native CPU-only `first_screen`

- First screen: `95.5 ms` (`365,778` allocations, `63,569,853` bytes)
- Steady frames 1..10: `14.86, 12.77, 12.47, 21.27, 12.25, 14.37, 11.71, 12.64, 14.85, 21.60 ms` (mean `14.88 ms/frame`)

### 2. In-app `CRANPOSE_FRAME_STAGE_TELEMETRY_MS=0` (`DISPLAY=:0`, 73 steady frames)

| Stage (inside `AppShell::update`) | Mean | p50 | p90 | Max | Share |
|---|---:|---:|---:|---:|---:|
| `total_ms` (`dispatch + layout + scene`) | `15.72 ms` | `14.46 ms` | `20.15 ms` | `60.14 ms` | `100.0%` |
| `scene_ms` | `9.40 ms` | `8.86 ms` | `12.12 ms` | `34.54 ms` | `59.8%` |
| `layout_ms` | `6.26 ms` | `5.24 ms` | `8.94 ms` | `25.26 ms` | `39.8%` |
| `dispatch_ms` | `0.05 ms` | `0.00 ms` | `0.00 ms` | `3.04 ms` | `0.3%` |

### 3. `CRANPOSE_GPU_STATS=1` (frame #60 on Intel UHD 730)

- `encoders=2`, `submits=1`, `passes=2`, `pass_px=1.64 MP`, `copies=0`
- `uploads=5.28 MB` (`463` writes), `draws=1,715` (`shape=503`, `shape_verts=87,356`, `image=41`, `text=267`)
- `isolated_layers=160` (`layer_cache`: `hit=40`, `miss=0`, `100.0%`)
- `text_glyph_atlas`: `hit=65,347`, `miss=0`, `runs_collected=441`

### 4. Callgrind steady profile (`steady_frames`, 20 frames after 20 warmup)

- Total: `1,311,455,578 Ir` (`65.57M Ir/frame`), `malloc=1,287/frame`, `realloc=14.4/frame`

#### Inclusive phases

- `44.30%` (`29.05M Ir/f`): `Scene::update_from_applier` (`append_draw_nodes` `25.49%` / `16.71M`, `command_item/style_shared` `22.75%` / `14.92M`)
- `23.47%` (`15.39M Ir/f`): `run_layout_phase_in_context` (`measure_layout_with_options` `22.31%` / `14.63M`)
- `19.32%` (`12.67M Ir/f`): `RendererFrontend::build_frame_packet_inner` (`wgpu::collect::collect_into` `15.90%` / `10.43M`)
- `9.17%` (`6.01M Ir/f`): `Composer::recompose_group` (`TickerChange` `2.82%`, `TickerPrice` `2.81%`, `ProgressLabel` `2.09%`, `TextLayouter::shape` `1.11%`)

#### Top self functions

| Share | Ir/frame | Function |
|---:|---:|---|
| `5.48%` | `3.59M` | `cranpose_render_common::scene_builder::update_named_nodes` |
| `5.10%` | `3.34M` | `LayoutBuilderState::measure_node_untimed` |
| `4.87%` | `3.20M` | `cranpose_ui_graphics::path_recording::record_path_fill` |
| `4.46%` | `2.93M` | `cranpose_ui_graphics::record::command_recording::LineRun::push` |
| `3.91%` | `2.56M` | `cranpose_render_wgpu::collect::push_content` |
| `2.64%` | `1.73M` | `cranpose_render_wgpu::collect::collect_into` |
| `2.42%` | `1.59M` | `FlexMeasurePolicy::measure_into` |
| `2.30%` | `1.51M` | `cranpose_render_wgpu::collect::collect_inline` |
| `2.15%` | `1.41M` | `Modifier::draw_behind::<Sparkline>` |
| `2.14%` | `1.40M` | `cranpose_render_wgpu::collect::collect_child` |
| `2.02%` | `1.33M` | `ShapeRecorder::push_trapezoids` |
| `1.90%` | `1.25M` | `scene_builder::translate_layer::translate_layer_from_data` |
| `1.41%` | `0.92M` | `ShapeRecorder::push_shaded` |

## Conclusion

Cranpose's ~62–64 fps on the 200 Hz Linux display is CPU-bound on one core (~15.7 ms/frame in `AppShell::update` plus outer packet/submit work, vs 5.7 ms GPU render time on Intel UHD 730), not a 60 Hz frame cap.
