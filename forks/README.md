# Upstream forks

Crates Cranpose ships patched, under its own names, until the fix is in a
released upstream version. Each is the crates.io source of the upstream
version, renamed, with Cranpose's patch on top as its own commit. The forks
start at the upstream version and are published by
`.github/workflows/publish.yml` ahead of the Cranpose crates. Cranpose's
crates name them by version; the workspace's `[patch.crates-io]` builds them
from this directory. Publishing skips a version crates.io already has, so a
change to a fork takes that crate's next patch version. Every fork above it
that names it directly then requires that version and takes its own next
patch version, up to the workspace's `wgpu` requirement. Each requirement on a
fork is exact (`=31.0.1`), which `just versions` checks: a released Cranpose
works with the forks that it was built with. An app that updates its lockfile
cannot pair it with a fork made for a newer Cranpose, or keep an old fork
beside a new Cranpose. The repository's formatting, spelling and diff gates
skip the forks.

Every target builds with the wgpu fork: one wgpu, with the same fixes, on
Android, iOS, watchOS, macOS, Windows, Linux and the web. A crate that names
naga's types beside the fork, such as one that hands a `naga::Module` to
`wgpu::ShaderSource::Naga`, takes naga through a dependency alias:
`naga = { package = "cranpose-naga", version = "31.0.1" }`. Its `naga` is
then the fork's, so the module fits. A `[patch]` of upstream `naga` cannot do
this: a patch replaces a package only with one of the same name.
`crates/cranpose-render/wgpu/tests/naga-alias` is such a crate, which every
workspace build compiles. A game engine that shares Cranpose's device, such
as Bevy, names `wgpu` and `naga` in crates it does not own. The app's
workspace patches each with a shim crate of the upstream name that
re-exports the fork and forwards its features, as the cranpose-engines
repository does for `wgpu`. A workspace that builds Cranpose from a checkout
patches `cranpose-naga` to `forks/wgpu/naga` beside `cranpose-wgpu`, and a
profile key `[profile.*.package.naga]` becomes
`[profile.*.package.cranpose-naga]`. A patch stays only while it gains enough
to justify the fork; each one is offered upstream.

## wgpu 31.0.1

The staging belt in `cranpose-wgpu` collects mapped chunks in a reusable
vector. The old queue allocated a block every 31 returns even when each
frame needed a single chunk. The callbacks hold the lock only for a push.
The belt takes the batch before it calls the device.

Core buffers put a one-shot mapping callback and its status conversion
in one box. The renderer polls the upload buffers as a batch. Every
request owns one reference until completion. Only a failed request
sets the error flag. Core defers application callbacks until it releases
the queue locks. WebGPU and custom backends use their usual callbacks.

The queue in `cranpose-wgpu-core` removes completed submissions from
the front of a deque. The newer submissions stay in place. A separate
list holds pending buffer maps in submission order. Each submission
holds a count. Completion advances the boundary by that count. A read
of an idle buffer joins the ready requests even during a submission.

The binder takes ownership of the recorded group. The encoder keeps a
reference for submission unless its last eight entries already include
that group. Each binding still validates its dynamic offsets. Submission
checks every distinct group, including groups replaced before a draw.

Upstream: <https://github.com/gfx-rs/wgpu>, commit
`c1581b33f57e9fa48a2fa9dcaa2f7d367abd4951` (`wgpu` 31.0.1). The forked
crates start at 31.0.1. `cranpose-wgpu-hal` carries the catch-up barrier,
the Vulkan memory allocator, the GL point size, the GL state tracker,
the web surface usages, the boxed GL copy commands, the Vulkan command pools
that give a burst's memory back, the GL shaders without the branches their
constants decide, the GL program status read only on failure, the GLSL
templates, the GL programs of an app's own shaders told to a recording run, the
GL link reads, the WebGL extensions, the GL varying minimum,
the presentable image identities (with weak-referenced non-volatile Metal
drawable tracking), the Metal multi-draws without indirect command buffers,
the WebGL frames drawn into the canvas, the GL bindings a
link already sets, the NUL after each GL debug string, the GL device
names compared without Unicode's case tables, the GL viewport limit,
non-blocking parallel GL link polling (with single-atomic `unreported_links`
early exit) and Metal prebuilt `MTLBinaryArchive` lookup/persistence (with
archive-backed shader label filtering so non-archived `.metallib` modules
never invalidate prebuilt archives, lazy writable archive creation,
file-descriptor-backed temp archive reads and recovery without an in-RAM
copy, and none on a device that names no GPU architecture: the iOS
simulator's and a macOS virtual machine's paravirtual GPU), whether a
pipeline cache holds pipelines not yet read out (Metal's archive adds, Vulkan's
data size), naga IR shared through `Arc` and,
on Linux, the hardware Vulkan drivers loaded directly beside a software
driver (skipping known PCI vendor libraries absent from
`/sys/bus/pci/devices`) below. `wgpu_hal::vulkan::Device::has_anv_fast_clear_bug`,
`arm_anv_pass_clear_rects`, and `clear_anv_pass_clear_rects` identify
Intel Mesa ANV through 26.3.x and issue scissored `vkCmdClearAttachments`
on un-occluded blended regions over fast clears while keeping `CCS_E`
compression.
`wgpu_hal::vulkan::Device::naga_options` gives the options with which the
device writes the SPIR-V of its own modules, so the stages that Cranpose
writes and keeps in a file are the ones that the device would write.
`cranpose-wgpu-core` requires those, forwards ANV scissored color-clear
tickets across deferred render passes, makes template modules, allocates
`zero_buffer` lazily on first zero-fill, initializes `IndirectValidation` lazily
on first `BufferUsages::INDIRECT` buffer, skips empty `PendingWrites` buffer
transit encoders on `Metal` and `Noop`, reuses one open `Metal` / `Noop`
command buffer across adjacent passes when no pre-pass clear or query work is
due (and opens queue submit `Transit` buffers lazily only for zero-fills, none
for the present state of a window's texture), uses
unretained `Metal` command buffers
(retaining HAL-created blit views and residency sets on `CommandBuffer`), lets
render pipelines drop their shader modules on every `wgpu-core` backend (`Vulkan` / `Metal` / `Dx12` / `Gl` / `Noop`), hands presented images back as they presented (and
forgets them on occlusion or request), sorts the entries of a bind group and
other short lists with one small sort, encodes a buffer copy without a heap
list, records each render pass into the emptied command list of an earlier one,
validates each submitted command buffer where it lies, presents a frame of
several command buffers without a second submission, sizes an encoder's
buffer or texture tracker to the device's high-water index on its first transfer
or buffer clear, keeps a recycling `TrackerIndexAllocator` free list sized to
its high-water index (minimum 64 once a resource type recycles), reserves a
16-entry floor on `CommandAllocator::free_encoders` and
`LifetimeTracker::mappings` on first use, exposes the GL
viewport limit and non-blocking GL link polling, hands each pipeline stage
the shader module's IR without a copy, keeps ray tracing behind the
`ray-tracing` feature and writes its log of API calls and resources in builds
with debug assertions alone. In a release build the features `api_log_info` and
`resource_log_info` bring those lines back, at the level Info.
`cranpose-wgpu` carries the background compiles, the pipeline readiness, the
kept swapchain images (`keep_presented_images` and
`forget_presented_images`), the GL viewport limit, WebKit
`TRANSIENT_ATTACHMENT` stripping, `RenderPipeline::await_ready`, serialized
background compile pacing, non-blocking GL link polling, the WebGPU feature
name table and the `ray-tracing` feature below and requires them.
`cranpose-wgpu` also tracks lost configuration failures on `CoreSurface` and exposes `Device::current_allocated_bytes`, `PipelineCache::has_unsaved_data` and `TextureView::format`, which a frame checks before it draws straight into a caller's view.
`cranpose-naga` carries `SOURCE_KEY`, which names its code in the caches of
translated shaders, the public list of the words that the GLSL writer reserves
(`back::glsl::RESERVED_KEYWORDS`), the SPIR-V opcode message, the `hit-objects` feature, the GLSL without temporaries read once, one SPIR-V variable for a built-in that several entry points of a stage take (the Adreno 650 links no stage of a module with two), and the non-generic `glsl::write_string` / `ResolveContext::resolve_dyn` / shared vector constant-evaluation helpers below; `cranpose-wgpu-naga-bridge` only requires it.

| fork | upstream |
| --- | --- |
| `cranpose-wgpu` | `wgpu` |
| `cranpose-wgpu-core` | `wgpu-core` |
| `cranpose-wgpu-hal` | `wgpu-hal` |
| `cranpose-wgpu-core-deps-apple` | `wgpu-core-deps-apple` |
| `cranpose-wgpu-core-deps-emscripten` | `wgpu-core-deps-emscripten` |
| `cranpose-wgpu-core-deps-wasm` | `wgpu-core-deps-wasm` |
| `cranpose-wgpu-core-deps-windows` | `wgpu-core-deps-windows` |
| `cranpose-wgpu-core-deps-linux-android-bsd` | `wgpu-core-deps-linux-android-bsd` |
| `cranpose-naga` | `naga` |
| `cranpose-wgpu-naga-bridge` | `wgpu-naga-bridge` |

Every library keeps its upstream crate name (`wgpu`, `wgpu_core`,
`wgpu_hal`, `naga`, ...), so code reads the same. `wgpu-hal`, `naga` and the
WebGPU backend of `wgpu` change; `wgpu-core` and `wgpu-naga-bridge` are forked
because each crate depends on the one below it by name. Cranpose's crates
take `naga` from the workspace's `naga` dependency, which names the fork.
`wgpu-types`, `wgpu-sync` and `naga-types` stay upstream. Upstream's
`wgpu-hal` 31.0.1 caps `mach-dxcompiler-rs` at 0.1.4, because 0.1.5 needs a
newer MSVC toolset than Visual Studio 2022 has. The fork's `wgpu-hal`
requires 0.1.7, the version Cranpose built with on wgpu 30.

### The patch: sampled textures wait only in the stages that read them

`wgpu-hal`'s Vulkan backend gives a texture's sampled use (`TextureUses::RESOURCE`)
the barrier stages vertex, fragment and compute. A pass that samples what
the previous pass drew therefore holds its vertex shading until that pass's
fragment work is done. Tile-based GPUs run vertex and fragment work in
separate queues, so on a Mali this drains the GPU at every dependent pass.

The fork's Vulkan device records whether any bind group layout lets a
stage other than fragment or compute read a texture. Until one does, a
sampled texture's barrier waits only in the fragment and compute stages;
command buffers begun after one does wait in upstream's stages: vertex,
fragment and compute. Upstream names no task or mesh stage in any barrier,
so experimental mesh shading stays as unsynchronized as it is upstream.
Cranpose's renderer samples textures in fragment shaders only.

A texture an earlier buffer left in a read state takes no new barrier, so
a vertex shader in a later buffer could read it before the earlier
buffer's writes are visible to it. Where a submission moves from buffers
begun before the change to buffers begun after it, the queue runs one
recorded barrier that orders all earlier work and writes before all later
work. Separate submissions already run one after another, and waits for
earlier reads need nothing more: a barrier's source stages include every
logically earlier stage. `just vulkan-sync` checks these cases under the
Khronos layer's synchronization validation.

On a Huawei Mate 20 X (Mali-G76), Showcase scrolling went from 29.9 ms to
21.7 ms a frame (4 ABBA legs each). Dawn ships the per-binding version of
the same fix ("Improve Vulkan synchronization").

### Compact Vulkan diagnostics

The fork also defines compact `Debug` output for Vulkan samplers and texture
views. These implementations omit the Vulkan create-info and raw format fields.
The smaller output lets the linker remove ash's large enum-name formatters.
Commit `aea67c5d8` records an ARM64 benchmark-library reduction of 85,872 bytes.

### Vulkan memory comes from an allocator of the fork's own

Upstream's Vulkan device takes its memory from `gpu-allocator`, whose blocks
hold 4 MiB or more, and gives a resource memory of its own only when the
resource is larger than a block. Every memory type of a Mali GPU is visible to
the CPU, and a frame there holds resources of many lifetimes: their free space
splits into small ranges, so a block with 2.9 MiB free held no free 512 KiB
range, and the GL memory Android reports for the process stays at the
allocator's peak. wgpu 31 also gives resources flagged
`MemoryFlags::TRANSIENT` a second allocator with blocks of its own.

`vulkan/memory.rs` sends every resource to one allocator. Resources share blocks
that start at the smallest configured size, 512 KiB at the least, in every
memory type. The blocks grow to a sixteenth of what the memory type already
holds, and never past an eighth of its heap. A resource from half of the first
block on gets a dedicated allocation (`VkMemoryDedicatedAllocateInfo`, core
since Vulkan 1.1; a Vulkan 1.0 device shares its blocks). One empty block of each type stays for buffers that come and
go. An image in a shared block takes whole pages of `bufferImageGranularity`.

A resource that finds no memory in one type tries each other type that fits it.
A device allows a limited number of allocations, 4096 on most: an app that holds
half of them shares the largest blocks for all that fits into one.

On a Huawei Mate 20 X (Mali-G76) at gauntlet tier 12 the blocks hold 23.8 MB
for 23.1 MB of resources, against 26.7 MB with blocks of 4 MiB, and the lowest
of 72 readings of the GL memory is 30.7 MB against 33.6. The DirectX 12
backend keeps `gpu-allocator`; Vulkan builds no longer hold the crate.

### GL programs write the point size only to draw points

Upstream's GL backend makes every vertex shader write `gl_PointSize`, so a
pipeline that draws points gets a defined size. WebGL counts that output
against the 15 varying vectors a program may link with (GLSL ES 1.00,
appendix A.7), and so does it count `gl_FragCoord`, which a fragment stage
reading `@builtin(position)` uses. On a Huawei Mate 20 X (Mali-G76, Chrome
154, ANGLE on OpenGL ES) a program with 14 vector varyings, the position
and the point size failed to link ("Could not pack varying gl_PointSize"),
and the same program without the point size linked. The general shape
pipeline of Cranpose's renderer has exactly those 14 vectors, so every
frame that drew with it failed validation and drew nothing.

The fork's GL device writes `gl_PointSize` only in the vertex stage of a
pipeline whose topology is a point list.

### GL shaders drop the branches their constants decide

Upstream's GL backend applies a pipeline's override constants and writes
GLSL for the whole entry point. A condition such as
`DRAWS_ARCS & (kind == ARC)` keeps its runtime side after the constant
becomes `false`, so both sides of every such branch reach the driver,
which compiles and links all of it. In Chrome on a Huawei Mate 20 X
(Mali-G76, ANGLE on OpenGL ES) each of Cranpose's seven shape programs
at start took 400 to 600 ms to link, on the page's only thread, and the
page drew nothing for 5.9 s after its first frame.

Before it writes GLSL, the fork's GL device folds each condition as far as
its decided operands allow (`false & x`, `true | x`, comparisons and bit
operations of constants, a call to a function that only returns a decided
value), puts the side of each decided `if` in its place, compacts away the
functions only the dropped sides called and validates the module again
(`wgpu_hal::auxil::prune`). A solid fill program went from 31 KB of vertex
and 25 KB of fragment GLSL to 13 and 12 KB, and its link from 510 to 30
ms. The frozen gauntlet frame on WebGL is the same to the pixel.

### WebGL pipelines build from GLSL templates

Upstream's GL backend gets a pipeline's shaders as a naga module, which on
the web means parsing the WGSL, validating it and writing GLSL on the
page's only thread. On a first visit to the gauntlet in Chrome on a Huawei
Mate 20 X that was about 0.3 s before anything showed, besides compiling
naga's own WebAssembly.

`wgpu_hal::GlslTemplate` is GLSL ES written at build time for one entry
point, whose pipeline constants are preprocessor macros, with the names the
backend binds its blocks, textures and varyings by. `ShaderInput::GlslTemplates`
gives the GL device a module of them. For a pipeline, the device works out
the template's `#if`s from the pipeline's constants and hands the browser
only the code they keep, with the constants the code reads defined after
the `#version` line: no naga runs, and the browser's compiler reads no more
than it would of naga's pruned GLSL. `wgpu-core` makes such a module with
`Device::create_shader_module_glsl_templates`, and `wgpu` with the safe
`Device::create_shader_module_glsl_templates` on a WebGL device, where the
browser checks the GLSL. Cranpose's build writes the templates
(`cranpose-gl-templates`). On that first visit, wiped Chrome on the Mate,
the gauntlet's content came 1.95 and 2.09 s after navigation with naga,
1.74 and 1.73 s with the templates, and its frames are the same to the
pixel.

### WGSL comment lines name the code that a constant rules out

A WebGPU browser folds a pipeline's constants after it read and checked the
whole module. Tint and the driver behind it then spend most of a glass
program's compile on code that the constants rule out. `wgpu_hal::kept_wgsl`
takes that code out of a WGSL text before the browser gets it. The text marks
it with `//#if`, `//#endif` and `//#define` lines, which `cranpose-gl-templates`
writes and the reader of the GLSL templates reads. To every other reader they
are comments.

### GLSL has no temporary for a value it reads once

naga's GLSL writer puts each loaded value, each named value and each call's
result into a temporary, also when one expression reads it. A browser and
the driver behind it compile all of that text while the page waits. The fork
writes the value where it is read when the move takes no work past a store,
a call or a branch (`back/glsl/moved_temporaries.rs`), so the driver gets the
same code in the same order. It does so for every GLSL module, the templates
and the shaders of a device at run time. Arm's offline compiler gives each
template of Cranpose the same cycles and registers as before.

### A page links naga for WebGL only when it asks for it

Upstream's WebGL device parses, checks and translates every shader with naga,
so each page that can draw through WebGL carries naga's parser, its checker
and its GLSL writer. A page whose shaders are all GLSL templates runs none of
them. The fork holds that code behind one slot of `wgpu-core`
(`device/wgsl_on_gl.rs`), and `wgpu::enable_wgsl_on_gl()` is the only function
that names it: a page that never calls it does not link it. The call needs no
device and a second one does nothing. A WGSL or naga module that arrives
before the call is invalid, and the device reports an error with the module's
label and the name of the function. The two parts of `wgpu-core` that build
shaders of their own, the indirect draw checks and the timestamp normalizer,
do not run on WebGL, which has no indirect draws and no timestamp queries.

An app calls nothing: Cranpose calls the function where an app's own shader
or the GPU device reaches it (`gpu_context`, `RuntimeShader`, `Volume`,
`Shaded`, `GuestView`). An app that takes `wgpu` without Cranpose calls it
before its first WGSL module for WebGL.

### A release build prints an error by its name and its text

`Error` requires `Debug`, so the table of each boxed error kept the derived
`Debug` of every type below it, down to the types of naga's IR. In a release
build `{:?}` of an error prints the name of the variant, the text with its
numbers and the same of the cause (`naga/src/error_debug.rs`, for naga and
`wgpu-core`). A build with debug assertions derives `Debug` and prints each
field.

### A WebGL build leaves out what WebGL lacks

A page downloads all the code that its functions can reach. `wgpu-core`
reached two parts that no WebGL page uses.

- `Device::require_features` and `require_downlevel_flags` first ask a list
  of what no WebGL 2 device has (`device/webgl_lacks.rs`): compute shaders,
  indirect draws, timestamps, pipeline statistics, external textures and mesh
  shaders. The compiler decides these checks and drops the code behind them.
- The command loop processes every kind of command. A WebGL page links
  playback of a render bundle when it records one. The same rule covers
  compute passes, buffer and texture clears, copies from buffers to textures,
  explicit resource transitions and query results. Each recording entry
  point supplies its encoder through a typed slot. Trace replay supplies
  every encoder because it takes commands directly. An empty compute pass
  remains valid. A compute pipeline still raises an error.

### GL programs read their shader status only when they fail to link

Upstream's GL device reads each shader's compile status and info log, then
the program's link status and info log, for every pipeline. In WebGL each
of these reads waits for a round trip to the GPU process, and the first
one also waits for the compile. The fork reads only the link status; a
failed link then reads the shaders' status and logs to report which stage
failed, and the program's log is read only for debug logging. In Chrome on
a Huawei Mate 20 X the gauntlet's pipeline creation at start went from
about 396 to 302 ms (two profiles each).

### WebGL enables only the extensions the device uses

`glow` asks for every WebGL extension it knows as it wraps a context, and
WebGL enables an extension when the page asks for it: each ask can wait
for the browser's GPU process. Chrome on a Huawei Mate 20 X offers 15 of
them, and asking for all took 16-24 ms of every start, before the page
could build a program. After `wgpu_hal::gles::ask_only_for_used_extensions`,
which Cranpose's web launcher calls, the device gives the context its own
`getSupportedExtensions` and `getExtension` while `glow` wraps it. They
answer only for the extensions `glow` or the device uses or that name the
adapter (`WEBGL_debug_renderer_info`, `WEBGL_lose_context`,
`KHR_parallel_shader_compile`, `EXT_disjoint_timer_query_webgl2`,
`WEBGL_provoking_vertex`), and the device deletes them after, so the prototype's methods answer again. Such an
adapter reports capabilities for those extensions alone: float render
targets, anisotropic filtering, per-target blending, sample shading,
compressed and 16-bit normalized formats and multiview are off on WebGL,
and Cranpose's renderer uses none of them. Without the call an adapter asks
for every extension, as upstream's does, so other users of the fork, such
as a game engine making its own device, keep them all. On the Mate the
page's extension asks went from 12-24 ms to under 2 ms.

### WebGL takes flat values from the first vertex

WebGPU gives a primitive the flat values of its first vertex and WebGL those
of its last one. Metal and Direct3D 11 know the first one alone, so a browser
on them writes the indices of each draw with flat values anew, or runs a
geometry shader. The device sets the first vertex through
`WEBGL_provoking_vertex` where the browser offers it. In Chrome on an M3 Pro
the GPU process of the gauntlet took 0.159 cores in place of 0.168.

### WebGL takes programs the page linked ahead

A page can link its first programs on the canvas's WebGL2 context while the
browser still reads its WebAssembly, so the browser's GPU process compiles
them in that time. The page leaves them in a `Map` in the context's
`linkedPrograms`, each by the texts of its vertex and fragment stages one
after the other. The device takes a program with the same texts out of that
map instead of compiling and linking its own, and reads its link and sets its
bindings as it does for its own. `glow` names only the programs that its own
`create_program` made, so the context's `createProgram` answers that one call
with the page's program. `Device::programs_linked_ahead` tells how many of them
no pipeline took yet: a pipeline of such a program starts no link, so a scene in
motion builds it without a wait for a still frame. Upstream has no such way in.

### GL pipelines share a program by its GLSL

Upstream's GL device keeps its programs by the ids of their shader modules.
Core makes a module for each pipeline of a shader it holds as IR, and
Cranpose makes one for each pipeline of a template with constants. So two
pipelines that differed in their blend or depth state alone compiled and
linked the same GLSL twice. The fork's device keeps a program by the GLSL of
its stages and the slots of its bindings, which are the program's state. A
texture that two shaders read through different samplers has the same GLSL in
both and another slot, so each has its own program.

### An encoder takes the commands of another

A frame knows what its passes read, and so what it copies ahead of them, only
once it recorded them. It then holds two encoders, the copies' and the passes'.
Each finished encoder is a command buffer of the driver, with a pool, a begin,
an end and a barrier buffer of its own at the submission. `wgpu-core` encodes
an encoder's commands when it finishes, so
`CommandEncoder::record_first` takes the commands of another encoder to run
ahead of its own and the frame needs one command buffer. The two lists stay
apart, so taking them moves no command. WebGPU in a browser cannot do
this and gives the encoder back.

### GL programs are read when a submission first needs one

WebGL answers a program query only once the GPU process has run every
command sent before it, and a phone's Chrome links one program at a time.
Upstream's GL device reads each program's link as it makes the pipeline,
so making the pipelines waits for every link. The fork's device sends the
link and leaves it unread; a submission reads the links of the programs it
uses before it replays its commands, so the read waits for the links alone
and not for the draws sent before them. Once a submission has waited for
a read, it also reads every other unread link: the GPU process has run
those links too, so each costs only its reply, where a later frame's first
use would wait for every frame sent before it. In Chrome on a Huawei Mate
20 X a gauntlet frame early after the first waited 12-43 ms for the one
program the first frame did not draw with; with the read in the first
frame, frames two to five took 25-30 ms less in all.

`Device::read_program_links` reads every unread link at once, outside a
submission. A page that builds pipelines ahead of their first draw, while
it draws no frames, calls it once the GPU has done the work submitted after
the last one, and the first frame that draws with them reads none. In
Chrome on the Mate a tab bar's first tap read 22 such links in its frame,
113 ms of a 262 ms frame.

`Device::defer_program_links` leaves every unread link to that call. On a
context without `KHR_parallel_shader_compile` the pipelines of those programs
are not ready (`RenderPipeline::is_ready`) until then, and no submission
reads their links except one that draws with them. The renderer defers the
links of its paced builds, so its frames keep the stand-ins and none waits
for a link. In Chrome on the Mate a program's link takes 105-338 ms with its
compile. Once a fence behind the link has passed, the read takes 3-6 ms and
the first draw 2-4 ms. Mesa on Linux compiles a program at its first draw. A
read behind that draw waits for the compile, so the renderer places a second
fence behind the first frame that it sends after a build.

`AdapterShared::completed_links` counts links finished by `Queue::submit` or
`Device::render_pipeline_is_ready`. `read_program_links` drains this counter
into `ProgramLinks::read`. Interim layers waiting on a parallel link still see
the landing after `unread_links` hits zero.

### GL programs skip the bindings a link already sets

Where shaders cannot name their bindings, the device binds each uniform
block and sampler by name once a program links. A link puts every uniform
block on binding point 0 and every sampler on texture unit 0, so the
device now skips the bindings at slot 0. WebGL answers a program's first
uniform block lookup only after the GPU process replies, so a program
whose blocks all sit at slot 0 now waits for no reply. In Chrome on a
Huawei Mate 20 X, 7 of the 17 programs read in the gauntlet's first frame
are such programs. Its waits went from 34 to 27, and the frame took 60.8
and 59.9 ms against 70.2 and 62.9 ms.

### The GL queue skips calls that set what the context holds

Upstream's GL encoder re-specifies every vertex attribute of a pipeline at
each draw whose buffers or first instance moved (four calls an attribute),
disables them all at each pipeline switch, and binds the scissor, textures,
samplers and uniform ranges again for every batch. On WebGL each call
crosses into JavaScript, is validated and serialized by the renderer, and
is decoded and validated again in the GPU process.

The fork's queue keeps the state a command buffer's commands have set
(`gles/gl_state.rs`): attribute enables, pointers and divisors, the
`ARRAY_BUFFER` and index buffer bindings, the program, scissor, depth and
stencil state, the default draw buffer's write mask, blend switch,
equations and factors, uniform buffer ranges, textures, samplers and the
active unit, each texture's base and max levels and each program's
first-instance uniform. A command that sets a value the context holds
makes no call, and a color target sets only the parts that change.
Disables wait for an untracked command or the end of the command buffer:
a draw's program reads only the attributes its pipeline pointed, GL and
WebGL fetch and range-check only those, and the next pipeline usually
enables the others again. Any command the tracker does not know forgets it
all, and the state starts unknown in each command buffer, as the device's
own calls run between them. A draw with no first-instance uniform makes no
`uniform1ui(null)`.

Cranpose's gauntlet at tier 8 made 24,200 WebGL calls a frame, 74% of them
attribute calls, and makes 9,800 with the same pictures. On a Mate 20 X in
Chrome 154 (6 legs each) the renderer's main thread went from 16.6 to
16.1 ms a frame and the GPU process's from 7.6 to 7.0 ms. With the
attribute disables deferred to the end of the command buffer and the
index buffer, texture levels, color targets and first instances tracked,
and the attributes of the last pointed buffer pointed first, it makes 4,600
calls a frame where it made 6,475 (headless Chrome at the Mate's viewport),
with byte-identical pictures. On the Mate in Chrome (8 visits each, one
session) the median rAF callback went from 13.78 to 13.68 ms.

### WebGL writes a buffer at once

`Queue::write_buffer` puts the bytes into a staging buffer and records a copy,
which runs before the commands of the next submit. The GL backend emulates the
staging buffer of WebGL with a block of the page's memory. So each write
allocated a block, zeroed it, filled it, handed it to `bufferSubData` at the
submit and kept it until the GPU had passed that submit.

GL takes the bytes with the call itself. The fork's GL queue writes them there
and then (`Queue::write_buffer` in wgpu-hal), after the commands of all earlier
submits and before those of the next. The browser gets the same calls with the
same bytes in the same order. A buffer that was mapped at its creation is
written so as well when it is unmapped, and its block is freed there. A copy to
the buffer that waits for the next submit, one of `write_buffer_with`, has to
land first: `write_buffer` submits what waits and writes then. The staging path
of `write_buffer` is not part of a page. WebGL fills a new buffer with zeros
itself, so the fork clears neither the padding of a vertex buffer nor what no
write reached.

The first writes of a WebGL context take turns between direct ones and copies. A
Mali-G76 (driver r18p0, Chrome on a Mate 20 X) drew the first bytes that
`bufferSubData` wrote in a context as the next `bufferSubData` left them, when one of
the two frames was heavy. A title that was drawn once stayed away. Neither a fence nor
a flush was a cure. A copy over those bytes did no harm. So each second batch of writes
goes into a buffer of its own, from which `copyBufferSubData` takes it; a batch is what
comes between two submits that draw. After eight batches all writes are direct, because
the driver had the fault in no later frame. The queue counts them, so the new device of a
restored context starts anew. The native GL backend copies from a mapped staging buffer
wherever the driver has `GL_EXT_buffer_storage`, as both Malis here do.

### Web surfaces can be copied and sampled; the WebGL canvas has no depth

Upstream reports only `RENDER_ATTACHMENT` for a WebGPU canvas, which takes
copies and sampling as well, and only `COLOR_TARGET` for a WebGL surface,
whose image is a texture of the GL backend's own. Cranpose draws a frame
straight into the presented image only when it can copy it and, for a
backdrop, sample it; otherwise it draws into a texture of the viewport's
size and converts that into the image in one more full-screen pass. The
fork reports the copies and sampling for both.

A WebGL canvas asks for no depth and no stencil. Chrome allocates both
(8.1 MiB at 1080 x 1975), whether a pass uses them or not. A pass that draws
into the canvas (next section) with a depth or stencil attachment panics.
Cranpose draws a 3D scene in a texture with depth of its own and lays that
over the page.

### WebGL frames draw into the canvas

A WebGL surface drew each frame into a texture of its own, and present
blitted it to the canvas upside down: every frame read and wrote the whole
canvas once more. In the fork a surface draws straight into its canvas's
drawing buffer, and present does nothing. The buffer holds the frame upside
down, as every GL target does, so the surface flips an `HtmlCanvasElement`
with the CSS `scale` property, which the browser's compositor applies as it
shows the canvas. The page that shows an `OffscreenCanvas` flips that
canvas itself. Cranpose reads pointer positions from `clientX` and
`clientY` against the canvas's rect, which the flip does not change. A pass
into the canvas leaves `drawBuffers` alone, which WebGL refuses on the
default framebuffer. The surface can be copied from and to within a frame
(`copyTexSubImage2D` and `blitFramebuffer`), but not sampled, so a frame
whose backdrop reads the page draws into a texture and converts it into the
canvas, as it would without sampling. The browser hands the canvas back
cleared after it shows it, so the surface's image has no identity and
Cranpose draws whole frames, as for a WebGPU canvas. The canvas's buffer
holds `Rgba8Unorm`, the surface's one format: the sRGB formats, whose
present converted the colors in one more pass, and `Rgba16Float` went with
the texture.

The canvas takes the size of a new configuration as the next frame begins. A
new size makes the browser wait for every command sent before it, and so for
every program that a page linked ahead. The toolbar of a phone's Chrome moves
10 ms after some pages linked theirs. The app then found another height than its
page had, and the wait held its page thread for 260 to 320 ms in 8 of 20 first
starts on a Mate 20 X. A resized window also keeps its last picture until the
next one is drawn.

On a Mate 20 X (Chrome 156, WebGL) the gauntlet's GPU ran 17-24% fewer
cycles a second, wrote about 700 MB a second less to memory and settled at
277-332 MHz against 332-415 MHz, with its frames pixel-identical. Board
pairs at tier 8 (four, 30 s legs) dropped 35 frames over 25 ms against 52
at the same frame rate.

### GL copy and attachment commands are boxed

The GL encoder records each command into a vector that the queue plays
back at submission, and every command took the size of the largest: 128
bytes on wasm32, set by the buffer and texture copies. The commands of a
frame stay alive until the GPU finishes it, several frames at once. The
fork boxes the payloads of the rare large commands (buffer clears, copies,
query result copies, attachment binds and resolves), so a command takes 48
bytes, the size of a vertex attribute.

Cranpose's gauntlet at tier 8 records about 6,100 commands for its main
pass, 59% of them vertex attribute commands: the pass's vector held 1 MiB
and holds 384 KiB. In Chrome on an M5 at the Mate 20 X's viewport, on
WebGL, the page's peak heap went from 22.2 to 20.7 MiB and its WebAssembly
memory from 28.1 to 25.8 MiB.

### Vulkan command pools give a burst's memory back

`wgpu-core` keeps every command encoder it made and reuses it once its
submission is done; `wgpu-hal` resets the encoder's Vulkan command pool
without `RELEASE_RESOURCES`, so the pool keeps the memory its command
buffers took. A tile-based driver takes command memory for each render
pass. On a Pixel 9 Pro (Mali-G715) the first frames of Cranslate's main
screen record 17 to 48 passes each while its glass panels capture and blur
what lies behind them, about 1,000 passes in 350 ms, and the driver took
that memory in chunks of 128 KiB and 576 KiB. The pools kept it: the GL
memory Android reported was 255 to 265 MiB with the screen idle after
launch, and 314 to 321 MiB after scrolling its lines, against 37 MiB for
a bench app without glass.

The fork's Vulkan encoder counts the render passes begun since its pool's
last reset (`vulkan/pool_trim.rs`). A pool that held at least 8 passes
gives its memory back, with `RELEASE_RESOURCES`, at the fourth reset in a
row that used less than half of that, and counts from that reset again.
A steady workload, light or heavy, keeps its memory, so its frames record
as fast as before; heavy frames between light ones keep it too.

On the Pixel, the idle main screen after launch held 161 to 177 MiB, and
after scrolling 161 to 181 MiB. Over the same scroll the present thread's
median render took 2.88 and 2.98 ms a frame against 3.13 and 3.28 ms
before (two legs each). Giving the memory back at every reset reached
142 MiB but cost the present thread 0.2 to 0.3 ms a frame.

### Vulkan command pools start with one command buffer

`wgpu-hal` allocated 16 command buffers whenever a pool had none left. A
driver may take memory for each before it records anything: the Mali-G31
of a Mi TV Stick allocates 25,064 bytes on its heap. `wgpu-core` keeps an
encoder with a pool of its own for each command encoder that is open or in
flight, so a Cranpose app with one canvas held nine pools and 144 command
buffers, 3.6 MB, of which a frame records two to four a pool. The fork
allocates one at first and as many as the pool holds each time it runs out,
up to 16 in one call.

### Vulkan records a pass's transitions at the end of the pass before it

`wgpu-core` learns what a render pass uses while it records the pass, so the
transitions ahead of it went into a `(wgpu internal) Pre Pass` command buffer
recorded after it and submitted before it. The end of a submission took one
more, `(wgpu internal) Finalize`. A frame of N passes recorded 2N + 3 raw
command buffers. Each costs a driver a begin, an end and the setup of its whole
state: Mesa's Intel driver runs about 29,000 instructions and writes 18 KB for
one. Vulkan lets a pool record several command buffers at once. So the hal
encoder has `set_aside`, `take_up`, `swap_aside` and `end_aside`: the command
buffer before a pass stays open while the pass records, takes the pass's
transitions at its end, and the pass's own takes the commands after it up to the
end of the submission. The same frame records N + 2. A pass with a compute pass
or a query's resolve beside it ends its command buffer as before. A backend
whose `CommandEncoder::sets_aside` is false, DX12 among them, keeps the old
order.

### WebGPU pipelines compile in the background

On the WebGPU backend `createRenderPipeline` hands the browser each
pipeline as it is created, and Chrome's GPU process compiles them one after
another on its main thread while nothing it is given draws. On a first visit
to the gauntlet on an Apple M5, with no Metal shader cached, the twelve
pipelines of the first frame held it for 0.85 to 0.96 s; created through
`createRenderPipelineAsync` the same twelve compiled side by side in 0.21
to 0.25 s. The 19 pipelines the desktop demo's Liquid UI tab first needed
held every frame of the page 1.4 s, and another 0.2 s after.

`Device::compile_pipelines_in_background` sends every render pipeline the
device creates from then on to `createRenderPipelineAsync`. The pipeline
object exists at once; its draws are left out until the browser compiled
it, and from then on it draws. `Device::take_background_pipelines` returns
a future for the pipelines whose draws a pass left out since the last call,
which a renderer awaits to drop what it drew without them and draw again. A
pipeline created ahead of its first draw that compiles before a pass needs
it is never taken, so it causes no redraw. Cranpose's web shell turns
background compiles on as its renderer starts, and shows its first frame
only once it drew whole.

Chrome hands the page a compiled pipeline only after the page sent its GPU
process a call. A frame drawn right after a long task finds pipelines
compiled long before still compiling. `Device::deliver_background_pipelines`
sends such a call: it asks when the queue's work ended. Its future resolves
once the answer came, with every pipeline compiled before it. Cranpose's
web shell awaits it before its first frame draws.

`Device::compiles_in_background` tells whether a pipeline still compiles in
the background, taken or not. Chrome compiles several beside each other, on
threads the page's frames need too: on a Galaxy Tab S7+ twenty warm-ups
created within 0.4 s compiled over the next 4.5 s, the pipelines the page
had drawn without landed 200-300 ms later, and the frame they redrew missed
its vsync. Cranpose's renderer starts its next warm-up only when none
compiles.

`RenderPipeline::is_ready` tells whether a pipeline's draws draw: `false`
while the browser compiles it in the background, `true` on every other
backend. Cranpose's renderer draws
with a general pipeline that already compiled until a specialized one is
ready.

### Safari gets WGSL without texture and sampler `let`s

Safari 26 rejects WGSL that names a texture or a sampler with `let`, such as
`let texture = base_color_texture;`, with "'texture_2d<f32>' cannot be used as
the type of a 'let'". That is the `texture_and_sampler_let` language feature,
which Chrome has and WebKit does not. Bevy 0.20's PBR shaders use it in 32
places, so on an iPhone every material with a texture failed to build its
pipeline and was not drawn.

The `portable-wgsl` feature reads, on a WebGPU device whose browser does not
list the feature in `navigator.gpu.wgslLanguageFeatures`, every WGSL module
that has such a `let` with naga and writes it back without the names, so
the texture or sampler is written where the name was used. A browser that
has the feature gets the source as it is. The feature adds naga's WGSL
reader and writer to a wasm build, so only crates that bring such shaders
turn it on: `cranpose-bevy` does on the web.

### GL contexts keep the 60 varying components the standard grants

Brave adds noise to WebGL parameters against fingerprinting, so on some sites
it reports 59 for `MAX_VARYING_COMPONENTS`, below the 60 that GL 3.3, GLES 3.0
and WebGL2 guarantee. `wgpu-hal` divided that by four, so the device allowed
14 inter-stage variables, and a pipeline with 15, such as Cranpose's shape
pipeline, failed validation on a GPU that runs it. Cranpose's HUD over a Bevy
game drew nothing in Brave on a Mate 20 X on github.io, while the same page on
localhost, where the noise left 60, drew it. The GL adapter now takes at least
60 components.

### Render pipelines let their shader modules go

`wgpu-core` keeps every shader module a render pipeline was made from for
as long as the pipeline lives. A `wgpu-hal` module made from WGSL or naga
IR keeps that IR to translate backend shaders during pipeline creation.
Cranpose specializes and folds each stage of a pipeline into its own
module. Every live pipeline therefore held the IR of both stages.

None of the `wgpu-hal` backends needs its shader module handles once
`create_render_pipeline` finishes. Vulkan destroys transient
`VkShaderModule` handles at once. Metal keeps its compiled
`MTLRenderPipelineState` plus stage library. DX12 holds only its compiled
`ID3D12PipelineState` with layout metadata. GLES stores its program handle
(plus owned pending `glow::Shader` handles before link finishes) and uses a
monotonic shader id so eviction cannot collide. Noop holds unit `Resource`
values. Render pipelines now drop their `Arc<ShaderModule>` references on
every `wgpu-core` backend (`Vulkan` / `Metal` / `Dx12` / `Gl` / `Noop`). The
caller's handle alone keeps a module alive.

On a Mate 20 X the gauntlet at tier 12 held 78.0 to 78.2 MB of native heap
on a second start (down from 81.4 to 82.2; PSS 149.8 down from 153.3 MB).
First starts held 1.8 to 2.0 MB less (three launches each; paired).
On an iPhone 17 Pro Max, Cranboard's keyboard extension held about 52 MB of
heap in module IR across 37 shader sources (2.75 MB of WGSL). The renderer's
shader cache now releases its own module handles on every backend too.
On WebGPU, `createRenderPipeline` and `createRenderPipelineAsync` consume the
mapped descriptor synchronously before returning the pipeline handle.

wgpu 31 defers `wgpu-hal` shader module creation for WGSL and naga inputs until
pipeline creation. `wgpu_core::device::Device::get_internal_counters` includes
live deferred `NagaModule` shader modules in `hal.shader_modules` through
`wgt::InternalCounter` (zero-sized without the `counters` feature). Tests can
still detect retained shader IR.

### Metal command buffers skip redundant reference lists

`wgpu-hal`'s Metal backend defaults `Settings::retain_command_buffer_references`
to `false`. Encoded command buffers and `Queue::wait_for_idle` use
`commandBufferWithUnretainedReferences`. `wgpu-core` keeps submitted resources
alive until the signal fence completes. `CommandBuffer` keeps HAL-created
objects alive (`_icb_resources` and format-reinterpreted blit views in
`_retained_textures` plus residency sets in `retained_residency_sets`).
`Queue::present` still uses a retaining command buffer for `presentDrawable`.

### Metal and Noop reuse one command buffer across adjacent passes

`wgpu-core` normally ends the HAL command buffer around every render and
compute pass so it can prepend a `(wgpu internal) Pre Pass` buffer for resource
transitions, plus a `(wgpu internal) Transit` buffer at submit time. On `Metal`
(where inter-pass hazards are tracked inside one `MTLCommandBuffer`) and `Noop`,
`transition_buffers` and `transition_textures` are no-ops. Splitting each pass
created extra render command buffers (`38` commits across a 3-frame warm second
start on Apple M3 Pro; `157` across a warm first start), each allocating AGX
driver memory (`1024K` plus `768K` and auxiliary `IOAccelerator` chunks).

When `Device::needs_transition_barriers` is `false` (`Metal` / `Noop`):

- `encode_render_pass` keeps recording into the already-open encoder whenever
  the pass has no timestamp or occlusion queries, no active indirect draw
  validation, no indirect draw or query or bundle commands and no pending
  discard fixup (`pass_avoids_discard_fixup` splits whenever a discarded
  surface is 3D, bindable or loaded with `LoadOp::Load`). Tracker scopes merge
  and drain pending transitions without building barrier vectors.
- `encode_compute_pass` reuses the already-open encoder whenever no pending
  discarded surface carries `TEXTURE_BINDING` or `STORAGE_BINDING`.
- `Queue::submit` opens `(wgpu internal) Transit` lazily via
  `InnerCommandEncoder::open_transit` only when buffer or texture zero-fill
  initialization writes a clear command. Device tracker transitions still merge
  and drain without building barrier vectors.

The texture tracker drains each transition directly into the barrier list
in recording order. Backends without barriers drop the drain before any
texture lookup. The tracker keeps its storage for the next pass.

### Swapchain images come back as they presented

`wgpu-core` hands out every acquired surface texture as uninitialized, so
a pass that loads it gets a clear first, and a frame must draw the whole
window. Most platforms give an image back with the pixels it presented:
Android's buffer queue, Metal's drawables, wgpu-hal's own GL texture, and
DXGI swapchains made with the sequential flip. Cranpose's renderer draws
into such an image only what changed since the frame it holds.

Each backend tells its presentable images apart (`DynSurfaceTexture::
image_id`): Vulkan by the swapchain index, Metal by a monotonic ID bound via
a zeroing weak reference to each live, non-volatile `MTLTexture` drawable
(because macOS and iOS reuse `IOSurfaceGetID` integers when CoreAnimation
reclaims and recreates back-buffers via `removeBackBuffers`, and can purge
volatile backing storage in place), GL by its one texture or renderbuffer,
DX12 by the buffer resource. `Surface::keep_presented_images(true)`, asked before
the surface is configured, makes `wgpu-core` give each image a slot (8 at
once) and count whether it presented since the surface was configured;
such an image is handed out initialized and in the layout it presented in,
so a pass that loads it reads its pixels. A failed present, a discard, an
`Occluded`/`Lost`/`Outdated` acquire error, or an explicit
`Surface::forget_presented_images()` (called when a desktop or iOS window
returns from occlusion) forgets the kept state so the next frame into each
image draws whole. `SurfaceTexture::image` gives the slot and whether the
image is kept; a browser's WebGPU canvas, which keeps no frame by design,
gives `None`. For such a canvas Cranpose's renderer keeps the frame in a
texture of its own while frames change a small part of a heavy window, and
copies it into each image.

`SurfaceImage::images` gives how many images the surface hands out
(`AcquiredSurfaceTexture::images`): the Vulkan swapchain's image count, the
DXGI buffer count, the Metal layer's `maximumDrawableCount`, one for GL.
Until a surface has handed out that many since it was configured, or one
image twice, the next image may be one that holds nothing. Cranpose's
renderer then collects the whole page for it, where a page collected for
the part an image redraws would be refused and collected again.

A Metal layer makes its drawables as frames need them, so its third one may
come long after the first frame, with nothing in it. `Queue::copy_presented`
of `wgpu-hal` copies the picture presented last into such an image. Metal
alone has it: the layer's textures stay readable after their present, unless
the layer is `framebufferOnly`. `SurfaceImage::copy_of` names the slot whose
picture the image took, and `SurfaceImage::copies` says that the surface
copies so. The renderer then draws what changed since that picture. Without
the copy it would draw the whole page for the late image and keep a copy of
its composition for it. Vulkan gives no right to read an image that was
presented. `forget_presented_images` forgets the picture presented last too,
so no image takes a copy of it.

Keeping images also tells the backend at configure
(`SurfaceConfiguration::keep_presented`): a Vulkan swapchain is made
unclipped, since a clipped one may leave the pixels other windows cover
undrawn, and a DXGI one with `FLIP_SEQUENTIAL`, which keeps a buffer's
contents after its present where `FLIP_DISCARD` does not.

A frame that draws nothing new into a kept image submits no work. Vulkan's
present waits on the image's acquire semaphore only through a submission,
so the queue's present now submits once when no submission waited on it
yet.

On a Mate 20 X (Mali-G76, 4 images, FIFO) every frame of a probe that drew
a part of the window into a kept image read back equal to the frame drawn
whole (36 of 36).

### A buffer copy encodes its barriers without a heap list

`copy_buffer_to_buffer` collected its source and destination barriers,
at most two, into a `Vec` for each copy it encoded. A copy now keeps them
in an `ArrayVec` of two. Cranpose's uploads encode one copy for each
changed piece of shape data: about 325 copies in each steady frame of the
gauntlet, and as many heap allocations, now gone. Every backend gets the
same barriers.

### A NUL follows each GL debug string

The GL debug functions take a length with each string, so GL lets the
string end without a NUL. The Adreno driver of the Quest 3 copies the
message of `glPushDebugGroup` with `strlcpy`, which reads past that length
until it meets a NUL. Upstream hands GL a command buffer's label as a
`String` of exactly its length, and each marker of a command buffer sits
right before the next one. A 16-byte pass label such as `Scene Shadow Map`
fills its heap block, so the driver read on past the block. When the block
ended at a page that could not be read, the app crashed with SIGSEGV in
`strlcpy` within 1 to 3 s of its start. A test program on a Quest 3 gives the same fault on
every call of `glPushDebugGroup` with a string that ends at such a page,
and none with a NUL after the string. `glDebugMessageInsert` and
`glObjectLabel` give no fault in the same test. The command buffer now keeps
its label as a `CString`, and a NUL follows each marker it records
(`gles/debug_text.rs`). A label or marker ends at its first NUL, as the
driver reads it. The label takes one allocation, as before.

### GL devices report `MAX_VIEWPORT_DIMS`

GLES 3.0 clamps a viewport's width and height to `GL_MAX_VIEWPORT_DIMS`, which
can be smaller than `GL_MAX_TEXTURE_SIZE`. Upstream `wgpu` reports only the 2D
texture limit in `Limits`, so a caller that fixes an atlas viewport above the
attachment size cannot tell whether GL will clamp it. The GL adapter now reads
`MAX_VIEWPORT_DIMS` once when exposed, and `wgpu::Device::max_viewport_dims`
returns `Some([width, height])` on GL/GLES/WebGL and `None` on backends whose
viewport limit is at least their 2D texture limit.

### WebKit strips `TRANSIENT_ATTACHMENT`; web pipelines expose readiness and non-blocking GL links

WebKit's WebGPU implementation crashes `com.apple.WebKit.GPU`
(`kIOGPUCommandBufferCallbackErrorInvalidResource`) when multi-command-buffer
submissions use `TextureUsages::TRANSIENT_ATTACHMENT` (`0x20`). The WebGPU
backend strips `TRANSIENT_ATTACHMENT` on WebKit and on browsers whose
`GPUTextureUsage.TRANSIENT_ATTACHMENT` does not expose `0x20`, while keeping
it on Chrome WebGPU.

On WebGPU, `RenderPipeline::await_ready` marks an unfinished background
pipeline as left out so renderers can draw placeholder stubs instead of
blocking or blanking. `Device::read_program_links` counts the pipelines that
compile in the background and the ones that settled since the last call.
`Device::when_background_compile_settles` resolves at the next settled one. A
page paces `createRenderPipelineAsync` with both, one compile at a time where
`Device::serializes_background_compiles` (WebKit) and a few elsewhere. On WebGL2,
`wgpu-hal` detects `KHR_parallel_shader_compile`, polls
`COMPLETION_STATUS_KHR` without stalling `GL_LINK_STATUS`, and exposes
non-blocking `Device::poll_program_links` through `wgpu-core` and `wgpu`.

### Metal and Noop skip empty present transition submits

Upstream `wgpu-core`'s `Queue::prepare_surface_texture_for_present` collects
`PRESENT` texture transitions and commits a second command buffer on every
present. On `Metal` and `Noop`, `CommandEncoder::transition_textures` is empty.
Every frame doubled its submitted command buffers (`2 * presents`). The fork
keeps the tracker transition to `PRESENT` on `Metal` and `Noop`. It skips the
barrier vector and empty submit for normal frames. Uninitialized clears still
submit. Kept-image acquire waits still submit. Pending `queue.write_texture`
flushes still submit. Other backends stay unchanged and skip the
`pending_writes` lookup.

### Metal multi-draws keep the per-draw loop

wgpu 31's `wgpu-hal` lowers Metal multi-draws to indirect command buffers.
To decide whether a device can, `Adapter::open` compiles a probe shader,
draws one triangle through a GPU-generated command and reads the pixel back.
It then compiles the generation kernels. Every render pipeline compiles a
second pipeline state that indirect command buffers accept, and that state
is never in the prebuilt `MTLBinaryArchive`, so a cold start compiles it.
Cranpose issues no multi-draws. The fork clears the lowering's capability
in `AdapterShared::new`, as upstream does under `STRICT_WEBGPU_COMPLIANCE`:
a device opens without the probe, a pipeline compiles one state, and a
multi-draw takes the per-draw loop wgpu 30 took.

### Linux loads the hardware Vulkan drivers directly beside a software driver

The Vulkan loader loads every installed driver into a process that makes an
instance. Lavapipe, the CPU driver in the default Vulkan driver packages of
Ubuntu and Fedora, brings LLVM with it. Where a hardware driver is installed
too, `vulkan/direct_drivers.rs` reads the driver manifests from the loader's
directories, loads each hardware driver, keeps those that find a device and
hands them to the instance through `VK_LUNARG_direct_driver_loading` in
exclusive mode, so lavapipe and SwiftShader stay unloaded. A driver selection
in the environment (`VK_DRIVER_FILES`, `VK_ICD_FILENAMES`,
`VK_ADD_DRIVER_FILES`, `VK_LOADER_DRIVERS_SELECT`,
`VK_LOADER_DRIVERS_DISABLE`), a loader older than 1.3.238, a process that
gained privileges at its start (a set-user or set-group ID, or file
capabilities: `AT_SECURE`), a driver manifest in `/usr/local/etc/vulkan/icd.d`
(the default `SYSCONFDIR` of the loader, which the loaders of distributions
built with `/etc` do not read), a driver with a device that refuses loader
interface version 7 and a host where no hardware driver finds a device leave
the drivers to the loader. On an Intel host with lavapipe and NVIDIA's driver
installed, the bench app's launch held 20.6 MiB less at rest and 21.3 MiB
less at its peak.

The first eligible instance probes the drivers once per process. Other
instances wait for that result because the Vulkan loader's lock does not
cover these calls. The process keeps the selected libraries loaded so their
function pointers stay valid after the first instance drops. It also keeps
a decision to use the loader when the probe finds no suitable drivers.

An X server without DRI3, such as Xvfb, takes frames only from a software
driver. When no Vulkan adapter of such an instance presents to a window,
Cranpose calls `vulkan::load_drivers_through_loader`, which makes the
process's later instances load the installed drivers through the loader, and
opens the window's surface again on a new instance.

### Pipeline stages share the shader module's naga IR

wgpu 31 makes a `wgpu-hal` shader module for each stage of each pipeline it
creates. When the pipeline's override values change nothing, the stage
compiler cloned the shader module's naga `Module` and `ModuleInfo` into
the hal module and dropped the copy once the pipeline was made. Every
Cranpose stage is such a stage. `NagaShader` holds both behind `Arc`, so the
hal module takes the shader module's IR, and only a stage whose overrides
rewrite the module holds a copy of its own. Upstream tracks the copy as
wgpu#10543.

### WebGPU maps features through a table of their names

wgpu 31's WebGPU backend parses each feature name a browser reports with
`Features::from_str` and names each required feature with `Features::as_str`.
Both match against the names of every feature, native ones included; on the
bench page they took 11,943 bytes of wasm. The fork maps the features
`ALLOWED_ON_WEB_BACKEND` holds through a table of their WebGPU names, as
wgpu 30 did, with `shader-primitive-index` read as `primitive-index`. A
compile-time check keeps the table equal to `ALLOWED_ON_WEB_BACKEND`.

### An encoder shares its first error

An encoder keeps the first error of its commands for `finish` to report, and
its command buffer keeps the same error for the submission. A pass hands its
own error to its encoder when it ends. Upstream's copies the error in each of
these places, and a copy of `CommandEncoderError` can clone every error type of
wgpu-core. The fork moves the error out of the pass and shares it from the
encoder on (`EncoderError`), so no error type is cloned. The page of one text
is 14.6 KB smaller. Every encoder that ends holds an error of its state, which
`EncoderError` keeps without a block of its own.

### Ray tracing sits behind the `ray-tracing` feature

wgpu 31 encodes ray tracing passes, and `encode_commands` reaches them and
the acceleration structure builds whether or not a device can record them.
`wgpu-core` gains a `ray-tracing` feature, which `wgpu` turns on in its
default features. Without it an adapter exposes none of the ray tracing
features (`EXPERIMENTAL_RAY_QUERY`, the ray tracing pipelines, invocation
reorder, hit vertex return, acceleration structure binding arrays and the
extended acceleration structure vertex formats). A
device drops them too, also one imported from `wgpu-hal` with them enabled,
which `create_device_from_hal` takes without the adapter's check. The two
encoders leave the binary; a command that reaches them fails with
`MissingFeatures`. Cranpose builds `wgpu` without default features and
creates no acceleration structure. An engine that builds the fork without
`wgpu`'s default features, as Cranpose does, gets ray queries and
acceleration structures only when it names `ray-tracing`.

Such a build has no ray tracing error in `CommandEncoderError` either. A
command that fails for ray tracing gives `MissingFeatures`, so the texts and
the copies of `BuildAccelerationStructureError` and `RayTracingPassError`
leave the binary.

### naga's SPIR-V writer formats no opcode name

naga 31 checks the word count of each SPIR-V instruction it writes, and the
check's panic message formats the opcode with `Debug`. That message was the
one use of `spirv::Op`'s `Debug` impl, which matches each of several hundred
opcodes to its name. The fork's message prints the opcode's number. The
Android library of the bench app lost 33,440 bytes.

### naga's hit objects sit behind a default `hit-objects` feature

naga 31 adds the hit objects of shader execution reordering: WGSL built-ins
such as `hitObjectTraceRay` and their SPIR-V lowering. Cranpose's shaders use
none of them, and no device of a Cranpose build has the ray tracing features
they need. The fork's naga has a `hit-objects` feature in its default
features. Without it the WGSL front end reads the built-ins as unknown names
and the SPIR-V writer refuses hit object expressions and statements, so
their lowering leaves the binary. The fork's crates take naga without its
default features, and `wgpu-core`'s `ray-tracing` feature turns
`hit-objects` on. The bench app's Android library lost 19,264 bytes and its
wasm 6,065.

### Indirect call validation initializes on first indirect buffer

`wgpu-core`'s `Device::new` eagerly compiled two internal compute pipelines
(`Indirect dispatch validation` and `Indirect draw validation`) whenever the
adapter exposed `INDIRECT_EXECUTION | COMPUTE_SHADERS`. In `wgpu 31`, Metal enabled
`indirect_draw_dispatch` on the iOS simulator (`cfg!(target_abi = "sim")`). That
made every device open on the simulator parse WGSL and compile both compute
pipelines synchronously before frame zero. On `ios-sim-metal` effect-layers
launches, first-start `first_frame_ms` rose from 154–791 ms to 1697–3487 ms and
second-start peak footprint rose from 17.11 MB to 20.50–23.25 MB.

The fork keeps `indirect_validation` inside a `OnceCell` on `Device` and leaves
`indirect_validation_enabled` set at device creation so `PipelineLayout` flags
(`INDIRECT_BUILTIN_UPDATE`) match upstream even before any indirect buffer
exists. Both `create_buffer` and `create_buffer_from_hal` initialize the cell on
the first `BufferUsages::INDIRECT` buffer (including zero-sized ones). Every
indirect draw and dispatch command already checks `BufferUsages::INDIRECT` first.
Devices that never create an indirect buffer compile zero validation pipelines.
Callers that create indirect buffers get full upstream validation.
`create_buffer_from_hal` registers and guards the imported buffer before
fallible setup. `create_buffer` and internal bind group setup guard their HAL
handles too. A failed setup destroys those handles in reverse order and marks
the device lost when lazy initialization fails.

### Metal and Noop skip empty `PendingWrites` buffer transit encoders

`wgpu 31` added `PendingWrites::record_hoisted_barriers`, which clones written
`Arc<Buffer>` handles during recording and opens an extra
`(wgpu internal) PendingWrites Transit` command buffer before each batch of
staged writes. On `Metal` and `Noop`, `CommandEncoder::transition_buffers` is
empty. `PendingWrites` now skips hoisting and the empty transit command buffer
on those backends. Staging buffers still move into `temp_resources` until the
submission finishes.

Together with lazy `IndirectValidation`, hosted `ios-sim-metal` run `48034405477`
restored first-start `first_frame_ms` to 547 ms (peak 18.16 MB) and second-start
peak footprint to 16.75 MB (`peak_passes` 33, resting 13.90 MB).

### A submission validates each command buffer where it lies

`Queue::submit` in `wgpu-core` 31 moved the recorded state of each command
buffer (`CommandBufferMutable`) out of its lock, validated it, turned it
into `BakedCommands` and pushed that into a list of the batch. A second
loop read each entry back out of the list to process it. In a steady frame
of the `ticker-present` ledger scenario these moves copied about 6,000
bytes more than wgpu 30 did.

The fork validates each finished buffer under its lock, where it lies, and
marks it claimed by the submission. The processing loop then takes each
claimed buffer once, at its place in the batch. The submission builds no
list of the batch. A buffer
that appears twice in one batch reports `Submitted` at its second place, as
upstream does. A batch with an invalid buffer still fails whole. Every
buffer of it ends submitted, none of it runs and the device stays.
`wgpu/tests/queue_submit_batch.rs` checks this on the noop backend with the
invalid buffer before and after a valid one. Validation now runs under the
buffer's lock, so the lock ranks let `CommandBuffer::data` come before the
acceleration structure locks that validation takes. The processing loop
takes each buffer while it holds `Device::trackers`, so the ranks also let
`CommandBuffer::data` come after `Device::trackers`.

The steady-frame ledger's `ticker-present` scenario copied 265,607 bytes
per steady frame before the patch and 256,391 after it, with one `malloc`
call less. On wgpu 30 it copied 259,581.

### An encoder's state stays in one block

`CommandBufferMutable` is 1.8 KB. `CommandEncoder::finish`, `Queue::submit`
and `Device::maintain` moved it by value between the encoder, the command
buffer, `BakedCommands`, the list of the submission and the end of the
submission: 15 copies for each encoder. The fork keeps it in one `Box` from
the first command until the GPU has run them (`device/encoders_in_flight.rs`).
The crate `wgpu` has a recursion limit of 256: its
check that `CoreQueue` is `Send` goes through these types, one level more than
the default allows.

### The short lists of a frame live on the stack

A steady frame of the wall made 96 heap allocations. About 75 of them came
from lists of a few entries that `wgpu` built and dropped again. The fork
keeps these lists in place, with room for what a frame holds:

- the command buffers of an encoder and of a submission, and the encoders
  that the GPU still runs
- the semaphores of a Vulkan submission, with their values and stages
- the barriers between passes and at the end of a submission
- the colour targets of a render pass, and the set of subresources that
  wgpu's check for overlapping targets fills
- the dynamic offsets of a bind group, which a pass reads out of its own
  list of commands

`DynCommandEncoder::reset_all` takes an iterator in place of a `Vec`.

A `RenderPass` keeps its colour targets in the list of the finished command,
which holds one in place. An array for eight targets took 584 of the 928 bytes
that each step from `RenderPass::new` to the caller copies.

### A frame of several command buffers is one submission

`Queue::present` submits a barrier of its own when the surface's texture is
not in the `PRESENT` state. In upstream `wgpu-core` that was every frame on
Vulkan, DX12 and GL, for two reasons.

- `Queue::submit` moved the surface textures of a batch to `PRESENT` after its
  first command buffer. A later buffer that drew into the texture took it out
  of that state again. The fork moves them after the last buffer.
- No backend counts `PRESENT` among its ordered uses, so the tracker reports a
  step from `PRESENT` to itself. The fork makes no barrier of that step. A
  kept image that no submission used still gets a submission, which waits for
  its acquisition.

A submission costs a call into the driver and the kernel on Vulkan and DX12,
and a fence with a flush on GL.

`Queue::allocate_submission` took a submission index for each check whether
work waits, such as the ones in `Device::poll`. Now only a submission that
reaches the HAL queue takes one, so the numbers of `wgpu::SubmissionIndex`
count the submissions.
`crates/cranpose/tests/x11_one_submission.rs` counts them over the frames of
a moving app on X11.

### CoreSurface reports lost device configuration failures

In upstream `wgpu`, `CoreSurface` stores `configured_device: Option<Arc<Device>>`.
When `Surface::configure` fails on a lost device before any prior configuration succeeds, `configured_device` stays `None`.
The next `Surface::get_current_texture` call then panics through `handle_error_fatal`.
`CoreSurface` now stores `ConfiguredDevice` (`Unconfigured` / `Ready(Arc<Device>)` / `Lost`).
A failed `configure` with `DeviceError::Lost` or an invalid device stores `Lost`.
`get_current_texture` returns `SurfaceStatus::Lost` when `configured_device` is `Lost`. That matches `WebSurface`.
A later successful `configure` replaces `Lost` with `Ready(device)`.
Never-configured surfaces still keep upstream fatal behavior.

### On-demand backend allocated bytes on `Device`

Metal returns `None` from `Device::generate_allocator_report`, because `wgpu-hal`'s Metal backend delegates sub-allocation to the Metal driver. Upstream offers no safe way to read `MTLDevice::currentAllocatedSize` from the renderer's active `wgpu::Device` without `unsafe` `Device::as_hal`.

The fork adds `current_allocated_bytes(&self) -> Option<u64>` across `wgpu_hal::Device` through `wgpu::Device`. Backends default to `None`. The Metal HAL device reads `self.shared.device.currentAllocatedSize()`. Callers read active device GPU memory safely with zero per-frame work and no `unsafe` code outside the fork.

### BrowserWebGpu adapter vendor and architecture in `AdapterInfo`

Upstream `wgpu`'s `webgpu` backend leaves `AdapterInfo::driver` and `AdapterInfo::driver_info` empty even though `webgpu_sys::GpuAdapterInfo` already exposes `vendor()` and `architecture()`. `map_adapter_info` in `forks/wgpu/wgpu/src/backend/webgpu.rs` populates `driver` with `adapter_info.vendor()` and `driver_info` with `adapter_info.architecture()` so browser renderers can gate Intel Gen12 Mesa ANV fast-clear workarounds on real adapter info without extra JS probes.

### Concrete `glsl::write_string` and de-monomorphized `naga` passes

Upstream `naga::back::glsl::Writer<'a, W>` is generic over `W: fmt::Write`, so every crate that writes GLSL into a `String` (`wgpu-hal` and `cranpose-render-wgpu`) monomorphized the full GLSL writer independently under its own optimization profile instead of `cranpose-naga`'s `opt-level = "z"`. Similarly, `ResolveContext::resolve` monomorphized per closure caller (3 copies) and `gen_component_wise_extractor!` duplicated its vector-compose loop across every arity and scalar extractor.

`cranpose-naga` adds a concrete `naga::back::glsl::write_string(&mut String, ...)` helper compiled once inside `naga` (called by `wgpu-hal::gles::Device::naga_glsl`, `cranpose-render-wgpu`, and `cranpose-gl-templates`), delegates `ResolveContext::resolve` to a non-generic `resolve_dyn`, and shares one non-generic `eval_component_wise_vector` helper across `gen_component_wise_extractor!`. This removes ~194 KB from the shipped `perf-compare` WASM (-43 KB gzip -9) with identical GLSL output and public `Writer<'a, W>` API preserved.

### Update the fork

1. Copy the new upstream versions' crates.io sources over the crate
   directories (`src`, `build.rs`, `Cargo.toml`, licences, readme), as one
   commit.
2. Rename the packages and point the forked dependencies at their sibling
   directories (`package = "cranpose-..."`, `path = "../..."`), as before.
3. Reapply the patch, or drop the fork once upstream ships the fix.

## basisu 0.1.0

Upstream: <https://github.com/marcogomez/basisu>, the crates.io package of
0.1.0 (commit `cca5a1c8f90147a5f2b74bcabbc6329d30c9d6f2`). `cranpose-basisu`
keeps 0.1.0 and its library name `basisu`. `cranpose-xr` uses it for
`KHR_texture_basisu` KTX2 textures under the `gltf` feature.

| fork | upstream |
| --- | --- |
| `cranpose-basisu` | `basisu` |

### The patch: Zstandard decompression uses `ruzstd` 0.9.1

Upstream `basisu` 0.1.0 depends on `ruzstd` 0.7, which is covered by
`RUSTSEC-2026-0344`. The fork upgrades `ruzstd` to 0.9.1 and updates the two
`StreamingDecoder::new` calls in `src/transcoder.rs` and `src/xuastc/decode.rs`
to `ruzstd::decoding::StreamingDecoder::new`. The fork goes once an upstream
`basisu` release moves past `ruzstd` 0.7.

## tiny-skia 0.12.0

Upstream: <https://github.com/linebender/tiny-skia>, the crates.io package of
0.12.0. `cranpose-tiny-skia` keeps 0.12.0 and its library name `tiny_skia`;
`tiny-skia-path` stays upstream. `cranpose-render-common` draws stroked and
fake-bold glyph masks with it, and `cranpose-ui` draws SVG images with it
under its `svg` feature.

| fork | upstream |
| --- | --- |
| `cranpose-tiny-skia` | `tiny-skia` |

### The patch: a mask fills and strokes without a raster pipeline

Upstream fills a path into a `Mask` through `RasterPipelineBlitter`, and
strokes only into a `Pixmap`, through the same blitter. The blitter compiles
a raster pipeline, whose stage tables name every stage function of both
pipelines, so an image that fills or strokes one path links all of them.

The fork's `Mask::fill_path` draws through `MaskBlitter` (`src/mask_blitter.rs`),
which writes the mask's bytes with the integer arithmetic of the
low-precision pipeline: a lerp toward 255 by the coverage for an opaque
paint, and for a translucent one the paint's alpha scaled by the coverage,
then drawn source-over. The new `Mask::stroke_path` strokes as
`Pixmap::stroke_path` does: a stroke wider than 1 px is filled as its
outline, a thinner one is a hairline whose width scales the paint's opacity.
A mask holds the bytes that the alpha channel of a pixmap gets from an
opaque white paint in the `SourceOver` mode, and an image that only fills
and strokes masks links no pipeline. `RasterPipelineBlitter::new_mask` goes.

Cranpose's stroked and fake-bold glyph masks are byte-equal to the ones the
pixmap path drew (`crates/cranpose-render/common/tests/glyph_mask_stroker.rs`,
`crates/cranpose-render/pixels/tests/stroked_text_pictures.rs`). The shipped
ESP32 images went from 3,414,416 to 3,193,760 bytes on the E32R35T and from
3,416,048 to 3,195,216 bytes on the ES3C35P. The fork goes once upstream draws
masks without a pipeline.
