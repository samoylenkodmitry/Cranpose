# IntelliJ IDEA and RustRover

[Cranpose for IntelliJ](https://github.com/samoylenkodmitry/cranpose-idea) adds
component previews beside Rust source, a live layout inspector, Cargo controls,
saved run configurations and composable navigation. Its project tool window is
rendered with Cranpose. The [host template](https://github.com/samoylenkodmitry/cranpose-intellij-plugin-template)
provides the embedding layer for other IntelliJ plugins.

Find [Cranpose Studio on JetBrains Marketplace](https://plugins.jetbrains.com/plugin/34594-cranpose).
Signed versions awaiting Marketplace review are also available from
[GitHub Releases](https://github.com/samoylenkodmitry/cranpose-idea/releases) and
can be installed with **Settings → Plugins → Install Plugin from Disk**.

## Build previews on Windows

The IDE builds the preview with Cargo. A Windows x64 PC needs Rust, the MSVC C++
build tools, a Windows SDK and **C++ ATL for x64/x86 (Latest MSVC)**. Before the
first preview build the Cranpose panel checks them. When one is missing it names
the parts. **Install** opens the Visual Studio Installer with them selected, or
installs the Build Tools with winget on a PC without Visual Studio. Confirm the
installation there, then choose **Retry**. A build that stops with
`LNK1104: cannot open file 'atls.lib'` opens the same panel.

## Register component previews

Enable the `cranpose/preview` feature alongside your desktop features. Add a
parameterless fixture around components that require arguments:

```rust,ignore
use cranpose::{AppLauncher, Modifier, Text, TextStyle, composable};

#[cranpose::preview(name = "Compact", group = "Cards", width = 360, height = 180)]
#[cranpose::preview(name = "Dark", group = "Cards", width = 360, height = 180, dark = true)]
#[composable]
fn GreetingPreview() {
    Text("Hello", Modifier::empty(), TextStyle::default());
}

fn main() {
    AppLauncher::new().run(GreetingPreview);
}
```

The attribute registers compiler-provided function names, source files and lines.
It accepts `name`, `group`, `width`, `height` and `dark`. Dimensions must be
between 1 and 8192 logical pixels. Functions must be synchronous, take no
arguments or generic parameters, and return `()`. The attribute can be repeated
to define several viewport/theme variants.

The IDE builds a binary or example with its required Cargo features and the
direct Cranpose dependency's `preview` feature. It reads the executable path
from Cargo's JSON artifact stream, including custom target directories and
dependency aliases. A library can expose its fixtures through a small example
binary that links the library and launches `AppLauncher`.

## Keep state across hot-patched edits

The IDE's development runner applies function-body edits to the live preview.
The runner enables the `cranpose/hot-reload` feature in its private debug
build. Composition keys then follow source structure instead of absolute lines:

- Branch groups (statements, `let` bindings, closures, `if`/`match` arms and
  loops) are keyed by kind, a source name (callee, binding, condition or
  pattern) and their order among same-named siblings in the enclosing group.
- Call sites and `remember` are keyed by their line relative to the innermost
  enclosing group, and composable definitions by module and name.

An edit therefore keeps the state of everything it does not structurally
touch, including state below the edit in the same composable. Renaming a
binding, changing a condition or reordering same-named siblings starts those
groups fresh. The feature is never part of the default set and must not be
enabled in release builds; release keys are unchanged.

## Patch literals without an IDE

Enable `cranpose/hot-reload` in a debug build. Composable literals then read
through `cranpose::hot_patch`. The `cranpose-hot` host tool watches one source
file and sends every parsed literal to the running application after each save:

```text
cargo run -p cranpose-hot --features host -- \
    --app target/debug/my_app.exe --file src/main.rs
```

The application must have been built with `hot-reload`. The tool starts it with
`CRANPOSE_HOT_PATCH_ADDRESS` set. Supported literals are strings, booleans,
characters, integers and floats. A patch changes the value in the next
recomposition; `remember` state survives. This path is independent of any IDE.

Byte strings, C strings, byte literals and literals inside macros are left
untouched. Adding functions, types or signatures still needs a rebuild. The
IntelliJ runner keeps its own function-body patcher for those edits.

## Run the same application inside and outside the IDE

When both `CRANPOSE_EMBED_ADDRESS` and `CRANPOSE_EMBED_TOKEN` are present,
desktop `AppLauncher::run` and `try_run` use the embedded renderer. Without
them, the binary opens its normal desktop window.

In an embedded preview build, `CRANPOSE_PREVIEW` selects an exact descriptor ID
or an unambiguous function/display name. An absent value renders the normal
application root. A missing or ambiguous selector is reported as a launch error.
The IDE uses the full descriptor ID to distinguish variants.

The `embed` feature alone supports application embedding without component
registration or source instrumentation. Enable `preview` for registered
component variants and inspection metadata.

## Inspection protocol

The authenticated loopback host-message transport carries these channels:

| Direction | Channel | Payload |
| --- | --- | --- |
| App → host, after hello | `cranpose.previews.v1` | JSON array of compiled preview descriptors |
| Host → app | `cranpose.inspector.v2.request` | Unsigned request ID as decimal text |
| App → host | `cranpose.inspector.v2.snapshot` | JSON layout snapshot |

A snapshot includes its schema and request ID, capture duration, a truncation
flag, and primary-surface nodes in preorder. Node identities include allocation
generations. Each node has a parent ID, logical bounds, type, text, ordered
modifier properties, and composable source origins. Hosts can match selection
across captures by identity, discard old responses, and pick the frontmost
matching node by reverse traversal.

The host request caps a snapshot at 10,000 nodes. Captures happen on demand.
The `preview` feature retains modifier metadata and composition origins;
ordinary builds do not retain that data. Origins describe composable definitions,
including during partial recomposition. Custom nodes may have no origin.

The plugin sets `CRANPOSE_PREVIEW_RECOMPOSITIONS=1` for its debug preview process.
Each composable source origin then includes an optional `recompositions` count:
body executions after that instance's initial composition. Skipped bodies and
call-site markers do not increment it. Instances of the same function have
independent counts; removing and recreating an instance starts a new count.
Retained layout nodes read live counters, so inspecting a snapshot does not
force recomposition or layout. Tracking is disabled by default, and release
builds compile out its counters and updates even when the variable is set.

The lightweight `cranpose.recompositions.v1.request` channel accepts a decimal
request ID and replies on `cranpose.recompositions.v1.snapshot`. Its JSON contains
`schema: 1`, `requestId`, and `instances`, each with a unique `instanceId`, source
definition, and `recompositions`. It includes composables with no layout nodes
and omits removed instances. The plugin polls this channel for editor counters
independently of the layout inspector, groups live instances by definition, and
places their total above the function. Stopping the preview removes the inlays.

The human-readable `cranpose.inspector.v1.request` /
`cranpose.inspector.v1.snapshot` report remains available for text diagnostics.
Use the structured channel for tree navigation and properties.
