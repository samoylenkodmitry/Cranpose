# Cranpose vs Jetpack Compose on a device

Two apps with the same UI, element for element: `cranpose-app` (Rust, Cranpose
from this repository) and `compose-app` (Kotlin, Jetpack Compose).
`measure.py` runs them alternately on one Android device and measures both
from outside either framework. The gauntlet also runs in `views-app` (Android
Views with RecyclerView), `flutter-app` (Flutter, which picks Impeller on
OpenGL ES on the Mate), `rn-app` (React Native on the New Architecture with
Hermes), `nativescript-app` (NativeScript: TypeScript on V8 driving Android
views), `lynx-app` (Lynx: ReactLynx on PrimJS driving Lynx's native
elements), `maui-app` (.NET MAUI, fully AOT-compiled), `avalonia-app` (Avalonia
on Skia, fully AOT-compiled), `egui-app` (egui in eframe on OpenGL ES, in a
GameActivity), `slint-app` (Slint on Skia) and `web-app` (a web page in
Capacitor, on the device's Chromium WebView: the stack Ionic, Tauri and
Dioxus apps run on). The Rust apps share `perf-data`, and `rust-android`
packages them: each crate's folder is its Android module, behind one launch
activity that hands the native side the `am start` extras. The frameworks that
target the browser also run there, as pages in Chrome ("In a browser", below).

This file describes the apps and how they are measured, not results: the
nightly measures every framework at its latest stable release, and the
desktop demo's Performance tab shows each device's latest numbers with the
versions measured ("Every night", below).

## Scenarios

Each app takes the scenario and its size from intent extras
(`--es scenario NAME --ei rows 30 …`) and animates itself from its frame clock
(`withFrameNanos` / `next_frame()`). Both apps use the same animation rules and
per-frame workload, without touch input. Their work per second depends on the
frame rate. Workspace quote streaming separately targets the same 16 ms cadence.

`measure.py` uses a **heavy** load for each scenario so the apps expose more
of their frame work. `--load default` uses each app's lighter sizes. Record the device
model with every comparison because frame capacity varies by device.

| Scenario | What changes each frame | Heavy load | Stresses |
| --- | --- | --- | --- |
| `feed` | Endless `LazyColumn` of post cards that auto-scrolls. Each card has an avatar, 6 text blocks, a 24-bar gradient chart, and wrapping rows of chips and counters. Stable keys and content types. | 4 cards per row, everything at 0.3× size, 12,000 dp/s | Lazy composition, text layout |
| `ticker` | Quote rows each read the frame time and recompose: price and percent text change, and the bar width changes. | 72 rows | Recomposition, text shaping |
| `particles` | One canvas draws circles and rounded squares at positions computed from the frame time, read in the draw phase only. | 20,000 shapes | Draw recording, GPU fill |
| `counters` | One canvas draws a grid of numbers, large dark and small pale ones by turns, all of them new in each frame. The Cranpose app alone draws it, for the steady-frame ledger. | 24 × 60 numbers | First drawing of a text |
| `article` | Columns of long paragraphs, no two alike, scroll down and up as one page. A frame moves every text and changes none. The Cranpose app alone draws it, for the steady-frame ledger. | 2 columns of paragraphs of 400 characters, everything at 0.5× size, 600 dp/s | Long texts that move |
| `layers` | Tiles with text rotate, scale and fade through a graphics layer block that reads the frame time. Nothing recomposes or redraws. | 12 × 22 tiles | Animated transformed layers |
| `blurs` | Cards each sit in a foreground blur layer whose radius follows the frame time inside the graphics-layer block, so every frame misses the blur cache. The Cranpose app alone draws it for the steady-frame ledger. | 4 × 6 cards | Foreground blur batch misses |
| `blur_shader` | Cards chain a foreground blur with a rotated runtime tint shader inside the graphics-layer block, so every frame misses the cache and batches both blur and shader atlas passes. The Cranpose app alone draws it for the steady-frame ledger. | 4 × 6 cards | Foreground blur then shader batching |
| `backdrop_hit` | Static backdrop-blurred cards sit over colour stripes beneath a translucent top overlay whose alpha moves each frame, so stage packing runs every frame with backdrop cache hits. The Cranpose app alone draws it for the steady-frame ledger. | 4 × 6 cards | Backdrop blur stage hits |
| `backdrop_miss` | Backdrop-blurred cards over static colour stripes shift blur radius inside the graphics-layer block each frame, so every frame misses the backdrop cache and packs a full stage. The Cranpose app alone draws it for the steady-frame ledger. | 4 × 6 cards | Backdrop blur stage misses |
| `shadows` | Cards each cast a blurred drop shadow whose colour follows the frame time, read in the shadow's block only, so every frame blurs every shadow again. The Cranpose app alone draws it, for the steady-frame ledger. | 4 × 6 cards | Blurred shadow passes |
| `grid` | The container width follows the frame clock, so a flat grid of cells with wrapping labels is measured again every frame. | 30 × 12 cells | Flat relayout, text re-measure |
| `grid_layer` | `grid`, with every cell in a static rotated graphics layer. | 30 × 12 cells | Relayout under many layers |
| `deep` | The same width animation over 40 levels nested inside one another, each with a row of wrapping chips. | 40 levels × 6 chips | Deep relayout |
| `deep_layer` | `deep`, with every level in a static rotated graphics layer. | 40 levels × 6 chips | Relayout under nested layers |
| `charts` | A grid of charts drawn from a frame index, read in the draw phase only. Each chart fills the band between two series that cross, draws a gauge (a track ring and the arc of its value), strokes both series (one with round joins) and strokes a dashed target line. The Cranpose and Compose apps alone draw it. | 28 charts × 200 points | Path fills, strokes and dashes |
| `flings` | A lazy grid or a staggered grid of a million small cards takes a fling each second, or a pager of them turns a page each second. A fling follows one curve in both apps. The Cranpose and Compose apps alone draw it. | 4 columns, 6000 dp/s | Items that enter and leave during a fling |
| `workspace` | GPUI trading workspace: quote subscriptions, watchlist, chart, order book, trades and statistics. | 200 symbols, 16 hidden subscriptions | Text updates, clipping, scrolling and hover |
| `gauntlet` | Every stage at once (below). Advances a frame index each frame, never wall time. | tier 5 | Composition, layout, intrinsics, text, images, paths, shadows, layers |
| `wall` | The still wall (below): thousands of tiles that never change, a clock line whose text changes and a cursor outline that moves. Desktop and browser apps. | tier 20 | What a frame costs when almost nothing on the screen changes |
| `patchwork` | The patchwork (below): nine patches of the wall's tiles beside a chat. A frame changes one row of a patch, the places of its cards, two items of a row or one word, and the chat grows by a few characters. Desktop apps. | tier 17 | What a frame costs when a small part of the screen changes and the rest is reused |

Knobs:

- `feed`: `--ef speed`, `--ei fcols`, `--ef ui` and `--ei comments`;
- `ticker`: `--ei quotes`;
- `particles`: `--ei particles`;
- `layers`: `--ei tcols` and `--ei trows`, plus `--ez opaque true`, which fixes
  alpha at 1;
- `blurs` (`blur_shader` / `backdrop_hit` / `backdrop_miss`): `--ei tcols` and `--ei trows` (default 6 × 11 cards);
- `shadows`: `--ei tcols` and `--ei trows` (default 6 × 11 cards);
- `counters`: `--ei tcols` and `--ei trows` (default 6 × 11 numbers);
- `article`: `--ei fcols`, `--ei rows` (the paragraphs of a column, 30 by default),
  `--ei glyphs` (the characters of a paragraph), `--ef ui` and `--ef speed`;
- `grid` and `grid_layer`: `--ei rows` and `--ei cols`;
- `deep` and `deep_layer`: `--ei depth` and `--ei chips`;
- `charts`: `--ei charts` and `--ei points` (default 12 charts of 100 points);
- `flings`: `--es mode grid`, `staggered` or `pager` (default `grid`), `--ei fcols`,
  `--ef speed` for the speed at which a fling starts, and `--ei rows` for the
  lines of cards on a page of the pager;
- `workspace`: `--es mode quotes`, `scroll` or `hover` (default `quotes`);
- `--ez still true` holds the feed still, or starts the workspace at tick zero
  with its stream, automatic scrolling and synthetic hover stopped;
- `gauntlet`: `--ei tier` (1 to 16) and `--ei freeze K`, which stops on frame K
  for picture comparisons.
- `wall` and `patchwork`: the same two, with tiers 1 to 20.

### Gauntlet

Gauntlet combines scrolling cards with overlapping animated panels. Every frame
advances an integer index `k`. All frameworks use that index for motion and
text so a frozen frame shows the same workload and digits.

- **Ticker strip:** quote tiles in a flow row whose price and change text and
  bar change every frame: recomposition, text shaping and reflow.
- **Card grid:** a lazy grid scrolling 3 dp a frame. Each card has an elevation
  shadow and a border, a circle-clipped avatar bitmap, a two-line title, an
  annotated subtitle, four lines of body text, a progress bar and percent,
  a 48-point sparkline with a gradient fill, a chip flow row, and a footer of
  counters split by dividers in an `IntrinsicSize.Min` row. Every fifth card
  carries a translucent badge tilting in its graphics layer.
- **Deep clusters:** after every five card rows, a cluster of nested levels.
- **Stacked layers:** translucent dark panels stacked over the list, each
  220 dp wide, with a title, rows of eight numbered colored cells and a
  translucent white nested card with two lines of text. A panel's content
  never changes: each frame it drifts and tilts up to 6 degrees about its
  center, and its nested card tilts as far the other way. The panels overlap
  one another and the list, so every pixel under them blends several times.
  A framework that keeps a panel's drawing and only moves it does little
  work here; one that draws or lays it out again each frame pays for every
  cell.
- **Width:** the whole content's width follows `k` between 92% and 100%, so
  every visible node is measured again each frame.

Each app is written in its own framework's best idiom, not translated line by
line. Compose uses `LazyVerticalGrid` with full-span clusters, reads the
width in `Modifier.layout`, and isolates every per-frame read in its own small
composable or draw lambda. Cranpose uses `LazyColumn` rows (it has no lazy
grid yet, #1165), reads the width at the screen root above one argument-stable
call, and isolates the same reads. Both move and tilt each stacked panel in a
graphics layer whose block reads the frame, so the frame records no panel
again. Views uses a `RecyclerView` of card rows
and clusters, measures the width in a parent `onMeasure`, and redraws bars and
sparklines in `onDraw`. Flutter uses a `ListView` of rows, lays the width out
in a `SingleChildLayoutDelegate` that relayouts on the frame, rebuilds only the
changing texts in `ValueListenableBuilder`s, and paints in `CustomPainter`s
that repaint on the frame. React Native runs one JavaScript frame loop, so
each frame is one React commit: the changing texts, bars, badges and the
width are small memoized components reading the frame through
`useSyncExternalStore`, the list is a FlashList of rows, sparklines are Skia
paths, and the footer's dividers stretch in Yoga's row. NativeScript
advances the frame on Android's Choreographer: its own requestAnimationFrame
runs from the native choreographer's vsync, which the main thread serves
before its Java messages, so once frames take longer than a vsync the window
never reports its first draw. Its core layouts and labels are Android views
that the views on screen update with only what changed, the list is a
ListView whose two row templates each recycle their own kind, and sparklines
are an Android view written in TypeScript. Lynx runs ReactLynx's frame
loop on its background thread, so each frame is one React commit, as in
React Native, which Lynx applies to native views on its main thread. The
loop starts a frame only once the main thread has applied the last one:
left alone, the background thread commits every vsync and the main thread
falls further behind each frame. Lynx lays out on its own thread
(`PART_ON_LAYOUT`): with layout on the UI thread, the default, the window
never reports its first draw from tier 6 on. The list is a `<list>` of
deferred `<list-item>` rows: a row's components exist only while it is on
screen. Sparklines are `<svg>` elements whose markup each frame rebuilds.
R8 keeps Lynx and Fresco, its image library, whole: under their published
rules the sparklines and the avatars do not draw. MAUI advances the
frame on its animation ticker; views on screen set only what changed, the
list is a CollectionView of rows scrolled through its RecyclerView (MAUI
scrolls to items, not offsets), sparklines and bars are GraphicsView
drawables, and the footer is a Grid whose row is as tall as its tallest
cell. Avalonia advances the frame on the top level's animation frame
callback; controls on screen set only what changed, the list is an
ItemsControl over a VirtualizingStackPanel whose card rows and clusters each
recycle only their own kind, flow rows are WrapPanels, cards are Borders with
a box shadow, and bars and sparklines are controls that draw themselves.
egui lays out and paints the whole screen every frame, as immediate
mode does: boxes reserve their background and paint it once their content is
laid out, fixed-size pieces allocate their size and paint, and the list lays
out only the rows on screen from an anchor that moves as rows scroll off.
Slint declares the screen in compiled `.slint` markup: every per-frame value
is a binding on a `Clock.frame` global, flow rows are `FlexboxLayout`s, rows
come from a Rust `Model` as the `ListView` shows them, and a pure Rust
callback draws the sparkline paths; Slint components cannot contain
themselves, so a cluster's levels are boxes stacked from the outermost in.
The web page lays everything out in CSS, trims paragraph leading with
`text-box`, keeps only the rows on screen in the DOM, recycling rows that
scroll off behind a spacer as tall, and sets only what changed each
animation frame; sparklines are SVG paths in a box CSS stretches.

Each app moves and tilts the stacked panels in its own way. Views sets
each panel's render node properties; Flutter turns a `Transform` over a
`RepaintBoundary`, so the panel paints once; React Native, Lynx and
NativeScript set the panel view's transform; MAUI and Avalonia set its
render transform; SwiftUI applies rotation and offset effects; AppKit sets
the panel layer's position and transform; the web page and Dioxus set a CSS
transform on an element that `will-change` keeps on a compositor layer of
its own; Slint binds the panel's position and rotation to the frame;
Xilem memoizes the panel's content and sets only its box's transform. egui,
iced and gpui lay out and paint every panel again each frame, turning each
shape; gpui turns text as glyph outlines, as it draws no turned text. Fyne
draws no turned object, so its panels only drift.

| Tier | Columns | Scale | Ticker tiles | Cluster depth | Layers | Cell rows |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 1 | 1.0 | 8 | 6 | 1 | 2 |
| 2 | 2 | 0.85 | 12 | 8 | 1 | 2 |
| 3 | 2 | 0.7 | 16 | 10 | 2 | 3 |
| 4 | 3 | 0.6 | 20 | 12 | 2 | 3 |
| 5 | 3 | 0.5 | 28 | 14 | 2 | 4 |
| 6 | 4 | 0.45 | 36 | 16 | 3 | 4 |
| 7 | 4 | 0.4 | 44 | 20 | 3 | 5 |
| 8 | 5 | 0.35 | 56 | 24 | 3 | 5 |
| 9 | 6 | 0.3 | 72 | 28 | 4 | 6 |
| 10 | 7 | 0.27 | 96 | 32 | 4 | 6 |
| 11 | 8 | 0.25 | 120 | 40 | 4 | 7 |
| 12 | 10 | 0.2 | 160 | 48 | 5 | 7 |
| 13 | 12 | 0.18 | 200 | 56 | 5 | 8 |
| 14 | 14 | 0.16 | 240 | 64 | 5 | 8 |
| 15 | 16 | 0.14 | 300 | 72 | 6 | 9 |
| 16 | 20 | 0.12 | 400 | 80 | 6 | 10 |

The nightly uses one Gauntlet tier for all native frameworks on each device.
The Mate 20 X uses tier 12, the Mi TV Stick uses tier 3 and the M3 Pro uses tier 16.
The M3 Pro also measures Still Wall at tier 20 and Patchwork at tier 17.
The ESP32 boards use fixed layouts. The Performance tab lists results for each start.
[Performance results](https://samoylenkodmitry.github.io/Cranpose/?tab=performance)

`parity.py` launches two apps frozen on frame 120 and compares the two
captures the way the eye does: softened and cut into tiles. On frame 120 a
cluster sits mid-screen; on frame 240 one sits at the top of the list, where
its look-alike levels make the drift ambiguous. Each band of tiles
is found in the other capture up to 160 pixels higher or lower. Each tile is
then matched at the best offset within 8 pixels of its band's, by halves of
its quarters at the neighbouring bands' where they drifted differently. A
band whose tiles changed, as where the still stacked panels lie over the
list, matches them again at every offset a whole band matched at. A tile
that still differs on average is changed; a band that has drifted past the
other capture's edge, or behind its still content, is left out. Each
capture's tiles are found in the other, and the worse way decides. The
bands absorb drift: the frameworks put lines of text on different pixel grids,
so a list scrolled 720 dp shows its rows a few dozen pixels apart without
looking any different. Flutter rounds each line to whole logical pixels and
Compose rounds it up to whole device pixels. Any difference for the same
composable code is a Cranpose bug.

- Flutter and Slint set text slightly wider, so a few lines break a word
  earlier.
- React Native keeps a paragraph's leading above its first line and below its
  last.
- egui filters textures in linear light, so the striped avatars average
  lighter, and puts each glyph on a whole pixel.
- Views, MAUI and the web page put lines of text a pixel apart.

### Still wall

Each frame changes two small things on
a screen of thousands of nodes, so a framework that pays for the whole
screen each frame shows that cost, and one that pays only for what changed
does not. `desktop.py --scenario wall` measures it; `perf-data/src/wall.rs`
holds its data, and `shared-kotlin`, `flutter-app/lib/wall.dart` and
`slint-app/ui/wall.slint` follow it bit for bit.

- A top bar, 56 points tall, titled "Still wall".
- A clock line, 24 points tall: `frame k` in six digits, new each frame.
- The wall under it: tiles of the tier's size, 1 point apart and from the
  edges, as many as fit in its 1280 x 740 points. Each tile has a fill with
  2-point corners, its index in five bold digits at 0.30 of its height, then
  a dot at 0.22 of its height and three digits at 0.26, which its index mixes.
  Its padding is 0.06 of its height. Its text stays on one line.
- A cursor: a 2-point white outline over tile `(k * 37) mod tiles`.

Each framework builds the wall in its own idiom for still content. Cranpose
and Compose call the wall with arguments that never change, so no tile
composes again; the clock is the one composable that reads the frame, and
the cursor moves in a graphics layer. egui paints every tile each frame from
text it laid out once. iced builds the wall `lazy` on its grid. GPUI renders
the tiles as a view of their own, embedded `cached`. Flutter builds the tiles
once inside a `RepaintBoundary`. Slint makes the tiles from a model once,
draws them into one cached layer and binds only the clock and the cursor to
the frame. The web page builds the
tiles' elements once in a CSS grid and moves the cursor by a transform in a
layer of its own; Tauri shows that page in WKWebView, and Dioxus renders the
same grid from a tiles component that reads no signal. Xilem memoizes the
tiles on the grid. SwiftUI's tiles read nothing the clock changes, so it
evaluates them once. AppKit makes a Core Animation layer for each tile, its
dot and its texts once. Avalonia and Fyne place the tiles' controls and canvas objects once. Freya and
Vizia share `wall-canvas/skia_wall.rs`, which rasterizes the static tiles once
into one offscreen Skia `Image` snapshot and each frame blits that image, draws
the cursor outline and updates the clock text. In every app a frame advances an
integer index `k` (never wall time) and changes **0 tiles** — only the **1 clock
line** and **1 cursor outline** change each frame:

| Apps | Driver | Moving tiles / frame | Changing items / frame | Static tile cache |
| --- | --- | ---: | --- | --- |
| `cranpose`, `compose` | Frame index `k` | 0 | 1 clock text + 1 cursor outline | Argument-stable tile call; cursor in graphics layer |
| `flutter`, `avalonia`, `fyne`, `swiftui`, `appkit` | Frame index `k` | 0 | 1 clock text + 1 cursor outline | RepaintBoundary / persistent controls / Core Animation layers |
| `slint`, `gpui`, `rune`, `floem`, `xilem`, `iced`, `zgui` | Frame index `k` | 0 | 1 clock text + 1 cursor outline | Cached layer / cached view / lazy / memoized grid |
| `freya`, `vizia` | Frame index `k` | 0 | 1 clock text + 1 cursor outline | Shared `wall-canvas/skia_wall.rs` offscreen Skia image blit |
| `egui`, `bui`, `makepad` | Frame index `k` | 0 | 1 clock text + 1 cursor outline | Immediate / full redraw from pre-laid-out tile data |
| `skjar` | Frame index `k` | 0 | 1 clock text + 1 cursor outline | Skjár's retained cache: the tiles draw once into its GPU cache atlas, which shows them as one textured quad |
| `web`, `tauri`, `electron`, `dioxus`, `ferro` | Frame index `k` | 0 | 1 clock text + 1 cursor outline | Static DOM / control grid; cursor moved by transform |

| Tier | Tile (points) | Grid | Tiles |
| --- | --- | --- | --- |
| 1 | 64 x 40 | 19 x 18 | 342 |
| 2 | 54 x 34 | 23 x 21 | 483 |
| 3 | 46 x 29 | 27 x 24 | 648 |
| 4 | 40 x 25 | 31 x 28 | 868 |
| 5 | 34 x 21 | 36 x 33 | 1,188 |
| 6 | 30 x 18 | 41 x 38 | 1,558 |
| 7 | 26 x 16 | 47 x 43 | 2,021 |
| 8 | 22 x 14 | 55 x 49 | 2,695 |
| 9 | 19 x 12 | 63 x 56 | 3,528 |
| 10 | 16 x 10 | 75 x 67 | 5,025 |
| 11 | 14 x 9 | 85 x 73 | 6,205 |
| 12 | 12 x 8 | 98 x 82 | 8,036 |
| 13 | 10 x 7 | 116 x 92 | 10,672 |
| 14 | 8 x 6 | 142 x 105 | 14,910 |
| 15 | 7 x 5 | 159 x 123 | 19,557 |
| 16 | 6 x 4 | 182 x 147 | 26,754 |
| 17 | 5 x 4 | 213 x 147 | 31,311 |
| 18 | 5 x 3 | 213 x 184 | 39,192 |
| 19 | 4 x 3 | 255 x 184 | 46,920 |
| 20 | 3 x 3 | 319 x 184 | 58,696 |

### Patchwork

One screen of nine patches beside a chat, where a frame changes a small part
and leaves the rest as it was. A framework that keeps what did not change
pays for the part that did; one that builds the screen again each frame pays
for all of it. Each patch changes in a way of its own, so each kind of change
costs the two designs differently, and no one design pays little for all
nine. Only the desktop apps draw it: the chat takes its tokens from a
thread. `desktop.py --scenario patchwork` measures it;
`perf-data/src/patchwork.rs` and `perf-data/src/chat.rs` hold its data, and
the other languages' files follow them bit for bit.

Under the top bar and the still wall's clock line the patches lie three
across and three down at the left, and the chat takes 320 points at the
right. A patch is a third of the rest of the width and a third of the
height, in whole points, and cuts what lies past it. It holds the still
wall's tiles at the tier's size, as many as fit.

- **Still:** tiles that never change.
- **Charts:** line charts that never change, each over 2 by 2 tiles: 512
  points on a line 1 point wide, so the points lie closer than a point apart
  at the higher tiers.
- **Recolor:** tiles whose fill changes, one row of tiles a frame, the next
  row down the frame after.
- **Cards:** cards that move every frame. A card is a header and rows of
  tiles, a quarter of the patch's rows. For 32 frames a new card slides in
  from above the patch and every other card moves down by a card, the last
  one out of the patch; for the next 32 the first and the third card move to
  each other's places and back, one over the other.
- **Reorder:** a wrapping row of tiles 1 to 3 tiles wide, in which two
  neighbours change places every frame.
- **Deep:** cells of 12 boxes nested inside one another around three digits;
  the digits of one row of cells change a frame.
  Each box pads its content by 6% of a tile's height. From tier 16, where
  a tile is 4 points tall, that is under half a device pixel on a 2x
  display: 0.24 points. Compose puts each padding side on a whole device
  pixel (`roundToPx`), and Cranpose does the same, so both draw such a nest
  as its innermost box alone, with the digits at the cell's corner. The
  Compose Desktop and the Cranpose apps show the same flat nests at tiers
  16 and 17, and the same rings up to tier 15. Frameworks that keep
  fractions of a pixel draw thin rings at every tier. The boxes and their
  work are the same in both pictures.
- **Scroll:** a list of rows of tiles, about 100,000 tiles long, that
  scrolls by one row a frame.
- **Paragraph:** one paragraph of five-digit words, three for each tile of a
  patch, in which one word changes every frame.
- **Pile:** translucent tiles of 2 by 2 tiles' size that lie four deep; one
  of them is opaque, another one every frame.

The chat shows an agent's answer as it arrives. A data thread sends tokens
through a bounded queue and waits while the screen is behind; a token is two
numbers, and the turn it walks through is a constant, so the data layer
costs nothing to speak of. Each frame the screen takes up to 4 tokens
without waiting and keeps its list at the end. A turn is a question in a
bubble, two headings, six paragraphs and a code block that appear 6
characters a token, a table that appears a row a token, an animated picture
of 16 frames and a row of three buttons: about 2,900 characters, most of
them text. The code is in DejaVu Sans Mono with its keywords, quoted text,
numbers and comments colored. Every typed block starts with its turn's
number, so no turn shows the text of another. Under the list a status line
shows a spinner, an SVG that turns 12 degrees a frame, and what the agent
does with the count of tokens, under a gradient that moves 6 points a frame.

Each framework builds the screen in its own idiom for content that mostly
stays. Cranpose and Compose read a state derived from the frame in each
tile, cell and nest, so a frame composes or draws again the row that
changed; their cards move in graphics layers, and their chat list reads the
number of blocks, so a token composes the last block alone. egui paints
every patch each frame from the still tiles' text it laid out once, and
builds the chat from its widgets, holding the blocks of the last two turns.
iced makes a row of tiles `lazy` on how often it changed, a card on its
number and a whole block of the chat on its place, and draws the charts
from one canvas cache. The web page touches only the elements of the row
that changed, moves the cards by transforms, gives each patch a layer of its
own, so a change in one patch paints no other, and appends to the chat only
what a token adds; its data thread is a worker. Tauri shows that page, and
Dioxus renders the same elements from components that read a memo of their
own row.

Flutter derives each row's value from the frame in a listenable that
notifies only when the value changes, keeps the cards and the patches in
repaint boundaries and moves the cards by a transform; its data thread is an
isolate. SwiftUI gives each row, card and tile an observable object of its
own, so a frame evaluates the views that read a changed one, and moves the
cards by an offset. AppKit makes its layers once and a frame sets the
properties that changed; a token appends to a text view's storage. Avalonia
and Fyne make their controls and canvas objects once, set the brushes or
texts of the row that changed and move the cards whole; Avalonia's lists
recycle their rows. Slint binds only the changing values to the frame and
writes the rows of its models that changed; a `FlexboxLayout` wraps its
reorder row. Slint draws the still patches, the scroll list's
rows and each recolor and deep row into cached layers; each of those rows
has a model of its own. GPUI embeds each row, patch and chat part as a
cached view and notifies the views that changed. Xilem memoizes a row on how
often it changed, a card on its number and a block on how much of it shows.
Rune memoizes the same parts and draws what stays as cached layers. FerroUI
and zgui give each row a signal that the frame loop sets when the row's turn
comes. BUI builds its element tree again each frame and keeps the layout of
the nodes that did not change.

What a framework lacks, its app replaces with the nearest thing it has.
egui, iced, GPUI, Slint, Rune, BUI and Fyne have no gradient for text and
color the status line glyph by glyph. Fyne draws no turned object and shows
the spinner from frames turned in advance. Slint, Xilem, Rune, FerroUI and
zgui show no animated picture by themselves, so their apps decode the
frames once and show one by its index, as Cranpose's app does; the web page
leaves the animation to the browser. Fyne's text is wider at small sizes, so
its paragraph breaks its lines two words earlier.

| Tier | Tile (points) | Grid of a patch | Tiles | Charts, nests | Cards x tiles | Paragraph words |
| --- | --- | --- | ---: | ---: | --- | ---: |
| 1 | 64 x 40 | 4 x 5 | 20 | 4 | 2 x 4 | 60 |
| 2 | 54 x 34 | 5 x 6 | 30 | 6 | 3 x 5 | 90 |
| 3 | 46 x 29 | 6 x 7 | 42 | 9 | 3 x 6 | 126 |
| 4 | 40 x 25 | 7 x 9 | 63 | 12 | 3 x 14 | 189 |
| 5 | 34 x 21 | 9 x 10 | 90 | 20 | 3 x 18 | 270 |
| 6 | 30 x 18 | 10 x 12 | 120 | 30 | 3 x 30 | 360 |
| 7 | 26 x 16 | 11 x 13 | 143 | 30 | 3 x 33 | 429 |
| 8 | 22 x 14 | 13 x 15 | 195 | 42 | 3 x 39 | 585 |
| 9 | 19 x 12 | 15 x 18 | 270 | 63 | 3 x 60 | 810 |
| 10 | 16 x 10 | 18 x 21 | 378 | 90 | 3 x 90 | 1,134 |
| 11 | 14 x 9 | 21 x 23 | 483 | 110 | 3 x 105 | 1,449 |
| 12 | 12 x 8 | 24 x 26 | 624 | 156 | 3 x 144 | 1,872 |
| 13 | 10 x 7 | 29 x 29 | 841 | 196 | 3 x 203 | 2,523 |
| 14 | 8 x 6 | 35 x 33 | 1,155 | 272 | 3 x 280 | 3,465 |
| 15 | 7 x 5 | 39 x 39 | 1,521 | 361 | 3 x 351 | 4,563 |
| 16 | 6 x 4 | 45 x 47 | 2,115 | 506 | 3 x 495 | 6,345 |
| 17 | 5 x 4 | 53 x 47 | 2,491 | 598 | 3 x 583 | 7,473 |
| 18 | 5 x 3 | 53 x 59 | 3,127 | 754 | 3 x 742 | 9,381 |
| 19 | 4 x 3 | 63 x 59 | 3,717 | 899 | 3 x 882 | 11,151 |
| 20 | 3 x 3 | 79 x 59 | 4,661 | 1,131 | 3 x 1,106 | 13,983 |

## Parity rules

- **Data:** `data.rs`, `shared-kotlin/dev/perfcompare/shared/PerfData.kt` (the
  Compose and Views apps), `flutter-app/lib/data.dart`, `rn-app/src/data.ts`,
  `shared-cs/PerfData.cs`, `shared-swift/PerfData.swift` and
  `fyne-app/data.go` implement the same xorshift generator, so every
  post, comment, quote and particle is identical. `data.rs` is `perf-data`,
  which the Cranpose, egui and Slint apps share; React Native, NativeScript
  and the web page share `shared-ts/data.ts`, MAUI and Avalonia share
  `shared-cs`, and SwiftUI and AppKit share `shared-swift/PerfData.swift`.
- **Fonts:** every app loads `/system/fonts/Roboto-Regular.ttf` and
  `Roboto-Bold.ttf` from the device and sets a 1.4 em line height. React
  Native registers them with its font manager, Lynx with its typeface cache,
  NativeScript copies them into the app's `fonts` folder, where its
  `fontFamily` looks, MAUI serves them from its
  own `IFontManager` and Avalonia from a font collection; the Huawei system
  font is wider. The bundled
  Noto Sans Merged declares 2.1 em of ascent plus descent, which Compose honors
  and Cranpose does not, so it cannot be compared. The workspace also loads
  `Roboto-Medium.ttf` and follows GPUI's 1.618034 em line height, including the
  leading above and below single-line labels. Compose uses centered line
  height, `Trim.None` and `includeFontPadding = false` for that contract.
- **Window:** the same fullscreen theme, `singleTask` and `configChanges`, and
  one arm64 build each.
- **Shadows:** egui has no elevation, so its cards draw Android's two
  elevation shadows themselves: the ambient one and the spot one cast from
  the light above the window's top centre, with Android's alphas, offsets and
  blur widths. egui's text uses its light theme, which blends glyph coverage
  as the other apps do.
- **Accessibility:** the apps keep the tree that accessibility services read,
  as their toolkits do by default. On Android egui builds AccessKit's tree
  every frame with a label for each text; on a desktop it builds the tree
  once an assistive technology asks, as the other desktop toolkits do. Its
  Android adapter attaches to GameActivity's view, which R8 must keep, and
  needs `accesskit_winit`'s `accesskit_android` feature, which egui-winit
  leaves off. Avalonia serves its tree by default. Slint's Android backend has no
  accessibility support, so the Slint app does none of this work.
- **Release builds:**
  - Compose: R8 with resource shrinking, not debuggable, and fully
    AOT-compiled with `cmd package compile -m speed -f`. That is Compose's best
    case; Play installs use `speed-profile`.
  - Cranpose: `opt-level = 3`, fat LTO, one codegen unit, `panic = "abort"`,
    and R8 for its Java.
- **Idioms:** both apps use the optimized pattern in their framework:
  - state is read in the phase that needs it (a lambda graphics layer, a draw
    lambda, the row's own recompose scope);
  - drawing allocates no per-frame objects;
  - lazy items have stable keys and content types;
    - numbers are formatted by hand.

## Workspace reference and interaction checks

The [GPUI reference fixture](reference/README.md) preserves the exact source patch,
font hashes and setup steps used for the desktop comparison.

The workspace follows `gpui_perf/src/showcase` from GPUI reference commit
`7ab23f46f2ba3a040ceb27d387383a2896bc5ae1`. Its canvas is 1280 × 820 logical
pixels, scaled uniformly to fit a narrower display. The light theme, tick-zero
market data and device Roboto files must match before comparing screenshots.
Crop OS chrome and the unused area below the Android canvas; compare the
client areas at the same logical size. Font rasterization and density rounding
can still differ across Android and macOS.

The layout contract includes a 40-pixel showcase toolbar, 256-pixel gallery
sidebar, 40-pixel workspace toolbar, 48-pixel icon rail and 28-pixel diagnostic
footer. The page header keeps its natural text height and 16-pixel vertical
padding. Dock tabs are 32 pixels high; middle and right columns are 460 and
380 pixels wide. One-pixel borders consume layout space. The selected quote
uses baseline-aligned prices and two equal columns of statistics. Charts keep
the same plot, price-axis and time-axis coordinates as GPUI.

The shared interactive controls are symbol search, dock tabs, quote streaming
and Off/Sidebar/Watchlist automatic scrolling. Search gains editing focus at
launch and opens Android's software keyboard when tapped. Alternate dock tabs show the
subscription count when opened, as GPUI does. Destination chips, market-filter
chips and chart-period chips remain static in the reference. Full gallery
pages, gallery refresh and GPUI's retention toggle are outside this workspace
benchmark; the corresponding unsupported Compose controls are disabled.

`quotes` delivers 16 quote events every 16 ms; `scroll` and `hover` deliver 8.
Automatic scrolling advances 32 logical pixels per frame callback. Hover
dispatches real mouse events through the view's input path: at x = 120 within
the watchlist row viewport, it visits each complete visible row's center and
bounces back, one row per callback. `still` disables this driver at launch.
The footer's **UI updates/s** counts frame-clock callbacks, while benchmark
reports measure presented frames independently through SurfaceFlinger.

Compose's device integration tests cover search input, keyboard visibility on
programmatic focus and real taps, opening and closing a dock panel, pausing and
resuming quotes, starting and stopping visible scrolling, and the visible
highlight produced by the hover driver:

```bash
cd compose-app
./gradlew :app:connectedDebugAndroidTest
```

For a paused reference capture, cold-launch each app with `--es scenario
workspace --ez still true`. Capture GPUI in a separate fixture with its stream
off before the first tick, light theme and those same three Roboto files;
preserve the original reference checkout and benchmark executable.

## Measurement

### Short A/B comparisons

`ab.py` compares two installed builds as briefly as the evidence allows. It
holds the device lock throughout and measures legs in pairs, A then B, or B
then A. In a pair each build starts twice: first with its data and caches
cleared by `pm clear`, as its install leaves them (the driver's compiled
shaders and Cranpose's pipeline cache among them), then a second time. Every
leg is one launch measured from its start command for 10 s (`--run`), nothing
left out: the launch, the first frame and the first seconds count as the rest
of the run does. The first and second starts are judged apart. From the
second pair on, it stops a scenario once fps, CPU per frame and
desired → present are each settled for both starts:
- **Same:** medians within half the threshold, and each build's own range
  narrower than the threshold.
- **Different:** ranges apart, with medians apart by the threshold times
  three with two legs a side, two with three, one with four.

The thresholds are 3% of fps, 3% of CPU per frame and 2 ms. After four pairs
anything still open is inconclusive.

CPU per frame is judged in cycles where the phone tells them for every leg,
else in milliseconds. A phone that lowers its clock takes more milliseconds for
the same work. The milliseconds stay in the data. A rise of them is a loss only
where every leg of B also showed fewer frames than every leg of A: the phone
then did not raise its clock in time.

```bash
python3 benchmarks/compose-vs-cranpose/ab.py --serial SERIAL --a cranpose-release --b cranpose \
  --scenarios gauntlet,feed,grid --output OUTPUT
```

`cranpose-release` is the Cranpose app built with `-PperfCompareSuffix=.release`,
so a second build installs beside the first. Every leg runs the same span,
whatever the build's frame rate.

`frameworks.py` measures every framework's app on the gauntlet for the
dashboard: one round by default (`--rounds`), the order reversed every round.
In a round each app starts twice: first with its data cleared, as its install
leaves it, then a second time. Every leg is one launch measured from its start
command for 10 s (`--run`), the same span for every app, and keeps the frames
of every second from the launch; the dashboard charts those seconds for every
framework, the first starts and the second starts apart. Clearing the data can
make the Mi TV Stick's file system write a checkpoint. An app that creates its
first folder meanwhile waits for it, whatever its framework: 0.4 to 1.8 s in
five of 32 traced starts, before the code of the app ran. A slow app runs the
whole span too, on every harness: `ab.py` and `frameworks.py` on the phones,
`desktop.py` on the Mac and `linux.py` measure every app for the same ten
seconds, and an app that failed a start is tried again at the next. In Chrome a first start begins with
Chrome's data cleared (`pm clear com.android.chrome`, then its first-run
screen passed with "Stay signed out"): only that empties its compiled GPU
programs, which DevTools' cache clearing and `pm trim-caches` leave. The
pages are served cacheable, so a second start reads its files, and Chrome the
code it compiled from them, from the browser's cache, as a site's second visit
does. Each leg records the app's frame rate and CPU per frame, its
PSS and the part of it GPU buffers hold (GL and EGL mtrack), each the mean of
six readings, and the mean clocks of the big cores and the GPU. `--install DIR`
first installs each app's `APP.apk` from DIR and compiles every app's Java with
`speed`, as the Compose app's best case.

```bash
python3 benchmarks/compose-vs-cranpose/frameworks.py --serial SERIAL --output OUTPUT
```

### Every night

`.github/workflows/perf-nightly.yml` measures main's latest commit at 01:30,
unless the dashboard already holds it. Cranpose runs twice: its latest
release (`cranpose-release`, once a release draws the gauntlet) and main.

1. macm3 updates the framework pins and prepares the Flutter and .NET SDKs once.
   It builds the Android and browser apps first. The Android runner downloads
   those artifacts while macm3 builds and measures the desktop apps. The Android release comparison reuses the Cranpose APK pair when available.
   The M3 Pro uses tier 16 for Gauntlet, tier 20 for Still Wall and tier 17 for Patchwork.
   The desktop and Chrome measurements hold the host lock for about seven
   minutes of apps at a time and run in jobs of their own. The build
   cache reuses apps with matching sources and toolchains. A failed build
   retries its previous pin. The nightly proposes working updates in
   `perf/framework-versions`.
2. The Mac the Mate 20 X is attached to builds Cranpose's APKs and compares the
   Cranpose release with main on the Mate. A job for each device then installs the
   same signed APKs: `just perf-measure-frameworks` on the Mate at Gauntlet tier 12
   and `just perf-mi-tv` on the Mi TV Stick at tier 3. Each device has a runner of
   its own, so the two capture concurrently. Each start lasts ten seconds. Each report includes the APK size and SHA-256.
3. `just perf-browser` measures the browser builds in Chrome on the Mate at tiers 8 and 10.
4. The ES3C35P and E32R35T boards run the animated demo and dashboard
   firmware for five seconds per boot. The [board comparison](../esp32/README.md) lists the frameworks
   for each layout.

Rune and zgui publish no release: their pins name a commit, which moves
most days. `versions.py bump` leaves them where they are. A night dispatched
with the `git_pins` input (`gh workflow run perf-nightly.yml -f git_pins=true`)
moves them to their repository's latest commit as well, measures a main the
dashboard already holds again, and the pull request
`perf/framework-versions` carries them with the pins of the other
frameworks.

Each run names the version of every framework it measured: the pins
`versions.py` reads, the Flutter SDK and .NET MAUI workload `build_apps.sh`
keeps at their latest, the phone's WebView, the Mac's Chrome or Safari's
WebKit, and the macOS SwiftUI and AppKit ship with. `python3 versions.py check` lists each pin beside
its registry's latest release.

The Performance tab of the desktop demo reads the runs from the `perf-data`
branch: the latest night's release against main, the trend, and the latest
framework comparison of each device. Chips choose what the trend and each
comparison show, including app size in MiB. The
[measurement guide](../../docs/performance_methodology.md) defines the artifact
size for each platform. Each framework there opens its gauntlet's source at
the commit measured.

### Long comparisons

Check the animation clock before comparing frame-driven workloads:

```bash
python3 benchmarks/compose-vs-cranpose/tests/android_frame_clock.py --serial SERIAL --app cranpose \
  --apk PATH --sha256 SHA256 --ocr OCR_EXECUTABLE \
  --viewport X Y WIDTH HEIGHT \
  --output benchmarks/compose-vs-cranpose/results/FRAME_CLOCK
```

This device check warms the paused, quote, scroll and hover workspaces, then
compares three public `UI updates/s` readings with the display refresh rate.
It allows 15% sampling tolerance plus one update, requires positive callback
progress and visible changes in active modes, and saves screenshots, capture
times and separate SurfaceFlinger timestamps. In active modes, the median callback
rate must also keep up with the median presentation rate within that tolerance.
This catches delayed animation delivery without requiring an overloaded app to
sustain the display rate. A paused workspace only repaints its footer and does
not need to present at the display rate. The same command supports `--app compose`.

The latency poller of `benchmarks/compose-vs-cranpose/perf_window.sh`
and the Mali reader end with the script, also when `adb`
drops the script midway. Before each leg the harness ends a sampler that an
older dropped run left on the phone and prints that it did. A leg beside the
samplers of a run that still goes on fails with that reason.

`benchmarks/compose-vs-cranpose/perf_window.sh` runs on the device for one
run, started right after the launch command, so adb round trips stay outside
the measured interval. The run's zero is the device clock read just before
the launch command. The report reads:

- **Presented frames:** `dumpsys SurfaceFlinger --latency <app layer>`, polled
  every `--interval` by a loop of its own and merged. SurfaceFlinger keeps 128
  frames on Android 10 and 64 on Android 17, half a second at 120 Hz, so pass
  `--interval 0.25` on a 120 Hz display. The clock and thermal samples run
  beside the poller: in the same loop, a slow `dumpsys thermalservice` made
  every fourth poll miss frames, and the busier app lost more of them. The
  report counts polls that fail to overlap the previous one
  (`latency_poll_gaps`); it should be 0. Each poll starts with the display's refresh
  period, which sets `vsync_ms` for the jank and missed-vsync counts.
  Per-layer timestats are not available on this Huawei build. Present times
  are in SurfaceFlinger's monotonic clock. Two reads of `dumpsys gfxinfo`'s
  header, before the start command and after the run, tell how far
  `/proc/uptime` is ahead of it, to a millisecond (`clock_offset_s`,
  `clock_offset_spread_s`).
  The report keeps the frames of every second from the launch
  (`fps_by_second`) and the time to the first frame, and counts seconds after
  the first frame with no present, so a slow start, a ramp or a stall cannot
  hide in the mean. When the first poll already holds a full history, frames
  of the launch may be lost and the run says so (`first_poll_full`).
  `frameworks.py` and `ab.py` count the first frame from the first present with
  content ([the rule](../../docs/performance_methodology.md#content)). For it
  they start each new build two or three times more beside `screenwatch/`, about
  3 s a start on a Mate 20 X. That tool needs a JDK, and a platform and build
  tools in the Android SDK. `measure.py` alone counts the first present of any
  kind.
- **CPU:** every process whose name starts with the app's package, with the
  ticks it spent since it started; the launch stopped the earlier ones, so
  these are the run's, its start included.
- **Presentation timestamp deltas:** Android 10 reports desired present time,
  actual present time, and frame ready time in that order. The report names the
  first-to-second delta `desired_to_present_p50_ms` and the first-to-third delta
  `desired_to_ready_p50_ms`. A zero or pending timestamp excludes only the
  affected delta; a valid actual present still counts toward FPS. No valid delay
  samples produces JSON `null` and `n/a` in the summary.
  The desired timestamp is selected by the producer. With Android's automatic
  timestamp, `Surface::queueBuffer` supplies the current monotonic time; an
  explicit timestamp can refer to a different point. Ready time comes from the
  buffer's acquire fence, with desired time substituted when no valid fence
  exists. These deltas measure neither GPU execution time nor input latency.
  See the pinned Android 10 sources for
  [field order](https://android.googlesource.com/platform/frameworks/native/+/refs/tags/android-10.0.0_r1/services/surfaceflinger/FrameTracker.cpp#234),
  [automatic timestamps](https://android.googlesource.com/platform/frameworks/native/+/refs/tags/android-10.0.0_r1/libs/gui/Surface.cpp#700),
  and [ready-time fallback](https://android.googlesource.com/platform/frameworks/native/+/refs/tags/android-10.0.0_r1/services/surfaceflinger/BufferLayer.cpp#367).
  Stock Android 10 HWUI defaults to automatic timestamps; render-ahead selects
  a future vsync timestamp. Cranpose requests Vulkan presentation time zero,
  which leaves the automatic timestamp in place. The Huawei vendor implementation
  has not been verified, so cross-renderer delay comparisons must not assume
  matching origins or that HWUI measures an entire frame from its starting vsync.
  See [HWUI timestamp selection](https://android.googlesource.com/platform/frameworks/base/+/refs/tags/android-10.0.0_r1/libs/hwui/renderthread/CanvasContext.cpp#413)
  and [Vulkan timestamp selection](https://android.googlesource.com/platform/frameworks/native/+/refs/tags/android-10.0.0_r1/vulkan/libvulkan/swapchain.cpp#1680).
  Historical raw reports retain their original field names and values; they must
  not be interpreted as proof of queue latency or rewritten as corrected data.
- **Cranpose runtime telemetry:** `present_return_to_display_ms` measures from
  the monotonic timestamp recorded after the present call returns to the actual
  presentation time returned by `VK_GOOGLE_display_timing`. It excludes time
  inside that call and is separate from the SurfaceFlinger deltas above.
- **Temperature:** the thermal HAL's live readings for the GPU, both CPU
  clusters, the phone shell and the battery, plus cooling-device levels,
  every 2 s. Temperature is a result in its own right, not a precondition.
  Runs never wait for the phone to cool.
- **Accessibility:** whether a service was bound before and after the run, from
  `dumpsys accessibility`. An app builds its accessibility tree for a bound
  service, which costs memory and CPU. The Performance tab names the subjects
  of a start that did not all run in the same state.
- **Throttling:** the GPU and CPU-cluster clock caps every 0.5 s. A cap below
  the hardware maximum, or a nonzero cooling level, marks the run throttled.
- **GPU cycles:** on a Mali GPU, `mali_cycles/` reads the GPU-wide active
  cycles every 100 ms from a process of its own, through Arm's HWCPipe, from
  before the launch to the run's end. Each sample keeps the active cycles a
  second (`gpu_mcycles_s`, in millions) beside the clocks, and the run keeps
  its cycles per frame presented (`gpu_mcycles_per_frame`). Cycles a frame do
  not change with the GPU clock, so they tell more GPU work from a lower
  clock. The harness builds the reader for the device's ABI with the NDK when
  its source changes and pushes it with `perf_window.sh`; a phone it cannot
  read reports no cycles. On the Mate 20 X a pair of tier 10 browser legs ran 44.0 and 49.7
  fps with it, 44.2 and 45.7 without.
- **CPU:** process and per-thread `utime + stime` from `/proc`.
- **CPU cycles:** the same time at the clocks of `/proc/PID/task/TID/time_in_state`,
  which holds a thread's ticks at each clock. Both are read at the run's end. A
  thread that ended takes its clocks along, and its time stays in the process's.
  It counts at the mean clock of the process's living threads. `cpu_clock_told`
  is the share of the time whose clock the kernel told. A run below 0.8 has no
  cycles, and milliseconds judge it. `cpu_mcycles_by_cores` splits the run's
  cycles by the cores that share a clock.
- **Clocks:** the GPU, DDR and three CPU-cluster clocks every 0.5 s. Mali-G76
  has no GPU timestamp queries, so the GPU clock that DVFS chooses is the proxy
  for GPU load. The clock files are the Kirin 980's. Elsewhere only the GPU
  clock is read, from the Mali node `/sys/class/misc/mali0/device/cur_freq`
  (the Pixel 9 Pro's, in kHz), each sample.
- **Memory:** the mean of six `dumpsys meminfo` readings after the window, while
  the app still draws. The Mali driver counts a screen image (9 MB on the Mate)
  as the app's only while the GPU works on it, so a single reading of one app
  jumps between two values.
- **Also:** `gfxinfo` for Compose only
  (HWUI does not see Cranpose's Vulkan surface).

Each scenario runs A B A B, then B A B A. With no cooling pauses, heat and any
throttling fall on both apps alike. Each run is a cold launch measured from
its start command for 10 s (`--run`), its first seconds included. Failed runs
are kept in the report.

```bash
(cd benchmarks/compose-vs-cranpose/cranpose-app/android && ./gradlew :app:assembleRelease)
(cd benchmarks/compose-vs-cranpose/compose-app && ./gradlew :app:assembleRelease)
(cd benchmarks/compose-vs-cranpose/views-app && ./gradlew :app:assembleRelease)
(cd benchmarks/compose-vs-cranpose/flutter-app && flutter build apk --release --target-platform android-arm64)
(cd benchmarks/compose-vs-cranpose/rn-app && npm ci && cd android && ./gradlew :app:assembleRelease)
(cd benchmarks/compose-vs-cranpose/lynx-app/page && npm ci && npm run build && cd .. && ./gradlew :app:assembleRelease)
(cd benchmarks/compose-vs-cranpose/nativescript-app && npm ci && npx ns build android --release --gradleArgs=-Pabis=arm64-v8a --key-store-path ~/.android/debug.keystore --key-store-password android --key-store-alias androiddebugkey --key-store-alias-password android)
(cd benchmarks/compose-vs-cranpose/maui-app && dotnet publish -c Release -f net10.0-android)
(cd benchmarks/compose-vs-cranpose/avalonia-app && dotnet publish -c Release -f net10.0-android)
(cd benchmarks/compose-vs-cranpose/rust-android && ./gradlew :egui:assembleRelease :slint:assembleRelease)
(cd benchmarks/compose-vs-cranpose/web-app && npm ci && npm run build && cd android && ./gradlew :app:assembleRelease)
python3 benchmarks/compose-vs-cranpose/measure.py --serial SERIAL --output benchmarks/compose-vs-cranpose/results/RUN --install --reps 2 --screenshots
python3 benchmarks/compose-vs-cranpose/summarize.py benchmarks/compose-vs-cranpose/results/RUN/report.json
```

### At 120 Hz without a phone

An emulator gives a 120 Hz display. The AVD needs `hw.lcd.vsync=120` and
`hw.gpu.mode=host` in its `config.ini`, and a system image with a 120 Hz mode.
The goldfish image's default refresh rate of 60 caps every layer vote,
Cranpose's and HWUI's alike. Forcing the peak rate, as the developer option
does, gives both apps the same 120 Hz:

```bash
adb -s emulator-5680 shell settings put system min_refresh_rate 120.0
python3 benchmarks/compose-vs-cranpose/measure.py --serial emulator-5680 --output benchmarks/compose-vs-cranpose/results/RUN --reps 2 --interval 0.25
```

### On a Mac desktop

`desktop.py` runs the gauntlet's desktop apps on a Mac, one at a time, each in
a window of 1280 x 820 points (`perf-data`'s `DESKTOP_WINDOW`). Each app reads
the tier from `PERF_TIER`, the frame to freeze on from `PERF_FREEZE` and the
Roboto files from `PERF_FONTS`; Cranpose takes `--tier=N` arguments and the
web page reads its address. `framecount/FrameCount.app` counts the frames the
window server composites for the window through ScreenCaptureKit, as
SurfaceFlinger counts a phone app's, and takes the pictures `--parity`
compares. `ps` counts the CPU time
of the app and every process it started, `footprint` the memory they hold at
the window's end and the part of it that is the GPU's (Metal's buffers and
textures, and the surfaces the window server composites), and `macmon` the
mean clocks of the performance cores and the GPU over the window, from the
chip's own counters and without root. Each round, one by default, measures
each app twice:
its first start after what the apps keep between launches is removed
(`app_state`: compiled Metal shaders, in the cache unbundled apps share and
in each bundle's own, the web views' WebKit caches, Chrome's Metal shaders and
the Cranpose app's pipeline cache; a browser app gets a new Chrome profile),
from a fresh copy of its program, as installing it leaves one (its bundle,
or its directory where its libraries lie beside it), then its second start
from that copy. macOS checks each fresh program on its first start. Every leg is one launch measured from its start for
10 s (`--run`), the same span for every app: FrameCount waits for the app's window, records the
time of every frame and says where its capture began, so the frames of every
second from the launch are kept. A leg disturbed by other processes stays in
the run, marked, and out of the medians. Desktop numbers feed the dashboard
only; merges are judged on the slowest phone.

**What a frame is.** ScreenCaptureKit reports a frame for a window each time
the window server composites the display again. Other windows can also trigger a composite. FrameCount hashes the window pixels at 1/8 scale and counts changes to the picture. Each leg records both `composited_fps` and `fps`.

Before its first leg and after its last, `desktop.py` asks FrameCount for the
state of the display (`--display`: its mode, its scale, whether it is awake and
the rate at which its display link ticks) and for the rate at which the window
server composites the display for a window that never changes (`--ambient`: 2 a
second on a quiet television). It will not measure, and exits with an error
after a run so that nothing is published, when the display is asleep, locked,
not 60 Hz or not 2x, when its display link ticks under 97% of its rate, or when
the ambient rate is above 5 a second in each of three reads. A notification
that slides in or the Dock's animation moves the display for a second or two,
so a read above 5 is followed by another one. A report keeps both states under
`display` with every ambient read, and each leg the rate and the longest gap of
its display's link.

A still window of FrameCount lies over the windows of the owner's apps in every
leg and every ambient read (`--cover`), so an animated picture in one of them
does not move the display. The app under test opens above it. The cover takes
no focus and no mouse input, and it closes with the leg, or when `desktop.py`
ends, killed or not. [display_cover.swift](tests/display_cover.swift) checks
this on the benchmark Mac. Whatever moves above the cover still stops the run.
A leg whose window another window hides fails: macOS stops the frames of a
window that nobody can see.

The static probe ignores mouse input. The [ambient cursor test](tests/ambient_cursor.swift)
checks the redraw rate with the pointer resting over the probe on the benchmark Mac.

| App | Stack |
| --- | --- |
| `electron` | Electron runs the same web layouts in its packaged Chromium runtime |
| `freya` | Freya components on Gauntlet and Patchwork, including the scrolling chat. Still Wall uses a cached Skia tile layer. |
| `vizia` | Vizia labels and custom views. The views use Vizia’s Skia canvas for Gauntlet and Patchwork. Still Wall caches its tiles. |
| `makepad` | Makepad widgets draw all three layouts through Makepad’s text and GPU drawing APIs. Draw lists retain the static tiles and charts. |
| `cranpose` | `cranpose-app`'s desktop binary |
| `compose` | `compose-desktop-app`: Compose Multiplatform on the JVM, drawing the composables `compose-app` draws, from `shared-compose` |
| `egui`, `slint` | the Android crates' desktop binaries; egui draws through eframe's default renderer, wgpu, where the phone's build uses glow |
| `iced` | `iced-app`: iced on wgpu |
| `gpui` | `gpui-app`: Zed's GPUI as `gpui-pre` publishes it |
| `avalonia` | `avalonia-app`'s desktop head, Native AOT |
| `swiftui` | `swiftui-app`: SwiftUI |
| `appkit` | `appkit-app`: AppKit's layer-backed views, laid out by hand, with a list that recycles its rows |
| `flutter` | `flutter-app`'s macOS runner, on Impeller |
| `web` | the web page in a Chrome app window |
| `tauri` | the same page in a Tauri window, on the system's WKWebView; the page asks the app for the tier and logs through its commands |
| `dioxus` | `dioxus-app`: Dioxus components over the web page's CSS, on Dioxus's desktop renderer (WKWebView) |
| `xilem` | `xilem-app`: Xilem's views over Masonry's widgets, drawn by Vello on wgpu |
| `rune` | `rune-app`: Rune's views over its own wgpu renderer, pinned to a commit since the repository publishes no crate |
| `bui` | `bui-app`: BUI's HTML-like elements, laid out by taffy; OpenGL 3.3 on Linux via `.gpu(true)` and CPU rasterized on macOS (crate `blenderui`) |
| `ferro` | `ferro-app`: FerroUI's declarative builders and signals over its Avalonia-derived controls, drawn by Skia |
| `zgui` | `zgui-app`: zgui's elements under a CSS style sheet, with signals, on wgpu and Vello, pinned to a commit |
| `floem` | `floem-app`: Floem's views over its signals, drawn by Vello on wgpu |
| `fyne` | `fyne-app`: Fyne on OpenGL, canvas objects the app places itself |
| `skjar` | `skjar-app`: Skjár, a toolkit for Odin, on Vulkan, pinned to a commit in `skjar-app/build.sh`; `skjar-app/scenes` draws the native-canvas scenes and the still wall through `skjar-app/main.odin` as instanced quads in one draw call; Linux only |

What each framework lacks and how its app does without:

- iced text has no line limit or ellipsis: a box as tall as the lines clips
  the paragraph. iced has no list that lays out only the rows on screen: the
  app keeps the first row on screen and its top, and sensors around the rows
  report their heights.
- GPUI draws text only upright: the badge's text is Roboto Bold's outlines,
  drawn as paths. Nested flex columns made GPUI's layout engine measure each
  cluster level again for its parent, so the levels stack in block layout.
  GPUI slows a window that is not in front to 30 fps; the app turns that off.
- Slint's Skia renderer draws through wgpu on macOS and tells the rendering
  notifier that a frame was drawn only with the `unstable-wgpu-30` feature.
- AppKit's views cost too much to move thousands each frame: a card, a row
  and a cluster are views, and what they show are Core Animation layers. A
  text layer draws again only when its text changes or a new width wraps or
  cuts it; sparklines are shape layers over a masked gradient.
- Tauri and Dioxus run their pages in WebKit services that launchd starts
  outside the app's process tree; `desktop.py` counts them as the app's.
  Tauri lets the page `desktop.py` serves call its commands through a
  capability for that address.
- Dioxus advances the frame on the page's animation frame, which it hears
  through `eval`, and serves the avatars and Roboto from a custom protocol.
  It has no list that renders only the rows on screen: rows report their
  heights through `onresize`, as iced's sensors do.
- Xilem has no wrapping row, no box that clips, scrolls or turns about its
  centre, no canvas, and shadows only on buttons and text inputs: the app
  adds Masonry widgets for these, with a view for each, and a widget that
  hands each animation frame to the app logic. Its labels keep the font's
  own line height and have no line limit, so a box as tall as the lines
  clips a paragraph, and the subtitle is three labels in a row. Its virtual
  scroll moves by whole rows, so rows report their heights, as iced's do.
- Rune, BUI, FerroUI and zgui have no list that lays out only the rows on
  screen: each app builds the rows from the first one on screen to the
  window's bottom, and every row reports its height once laid out (Rune's
  `on_layout`, BUI's `bounds_of`, FerroUI's `on_size_changed`, zgui's node
  bounds).
- Skjár reads its X11 scale from `Xft.dpi` alone: with `SKJAR_SCALE_ONE`
  set, `skjar-app` puts its window back to 1280 x 820 at a scale of 1 before
  the first frame. Skjár shapes no text: each glyph is its advance in one
  atlas, which the app bakes at its start with every face and size the scenes
  use. Skjár's licence asks whoever uses it by automated means, as the nightly
  does, to star its GitHub repository from an account of their own.
- Rune clips a paragraph with `max_lines` and draws the sparkline's fading
  fill as a gradient box under a white polygon above the line; the wall's
  tiles are one cached layer.
- BUI parses `line-clamp` and ignores it, so a box as tall as the lines clips
  the paragraph. Its canvas has no gradient fill: the sparkline's fill is six
  clipped polygon bands.
- FerroUI's sparkline is a polygon and a polyline sized from the card's
  width, and its panels turn through render transforms.
- zgui has no line clamp either: a box as tall as the lines clips the
  paragraph. It reads pictures by path or by registered bytes, so the avatars
  are PNG files in memory.
- A leg with no result says why in the report, beside its failure: whether
  the app was still running, whether it drew a frame, and the last line it
  logged.
- Floem uses Vello. It caches static tile layers on Still Wall and Patchwork.
- Fyne sizes an object before it knows its width, so the app wraps
  paragraphs and places every object itself, as Fyne's custom widgets do. It
  rotates no object: the badge stays upright. Its canvas has no path: the
  sparkline's line is 47 segments, and its fading fill is a vertical
  gradient under white polygons above the line, four side by side, since
  Fyne fills a polygon of at most 16 vertices.
- The JVM opens no window outside the login session, so `desktop.py` starts
  every app bundle through `open`. macOS then asks the user before such an
  app reads a removable volume, so the fonts and Chrome's profile sit in a
  temporary folder.

An app's CPU counts every process it started, the WebKit services launchd
starts for a WKWebView (Tauri and Dioxus), and the window server: SwiftUI,
AppKit and WebKit hand it layer trees to render, where a Metal app hands it
one surface. Each leg also records the window server's share alone, and the
cores every other process spent beside it.

FrameCount needs the Screen Recording permission once: `framecount/build.sh`
signs it with a requirement on its bundle identifier, so rebuilds keep it.
`macmon` comes from Homebrew (`brew install macmon`); without it a run has no
clocks.

```bash
sh benchmarks/compose-vs-cranpose/framecount/build.sh
(cd benchmarks/compose-vs-cranpose/cranpose-app && cargo build --release)
(cd benchmarks/compose-vs-cranpose/egui-app && cargo build --release)
(cd benchmarks/compose-vs-cranpose/slint-app && cargo build --release)
(cd benchmarks/compose-vs-cranpose/iced-app && cargo build --release)
(cd benchmarks/compose-vs-cranpose/gpui-app && cargo build --release)
(cd benchmarks/compose-vs-cranpose/avalonia-app && dotnet publish -c Release -f net10.0 -p:TargetFrameworks=net10.0 -r osx-arm64)
(cd benchmarks/compose-vs-cranpose/swiftui-app && ./build.sh)
(cd benchmarks/compose-vs-cranpose/appkit-app && ./build.sh)
(cd benchmarks/compose-vs-cranpose/flutter-app && flutter build macos --release)
(cd benchmarks/compose-vs-cranpose/compose-desktop-app && ./gradlew createDistributable)
(cd benchmarks/compose-vs-cranpose/web-app && npm ci && npx tsc -p tsconfig.json)
(cd benchmarks/compose-vs-cranpose/tauri-app && cargo build --release)
(cd benchmarks/compose-vs-cranpose/dioxus-app && cargo build --release)
(cd benchmarks/compose-vs-cranpose/xilem-app && cargo build --release)
(cd benchmarks/compose-vs-cranpose/fyne-app && ./build.sh)
python3 benchmarks/compose-vs-cranpose/desktop.py --output benchmarks/compose-vs-cranpose/results/desktop --tier 16
python3 benchmarks/compose-vs-cranpose/desktop.py --output benchmarks/compose-vs-cranpose/results/desktop-parity --parity --tier 5
```

### In a browser

The frameworks that target the browser run there too, as pages: the same
gauntlet, the same data and the same sources, compiled for the web. A page is
no app: it shares its browser's processes, its renderer is the browser's, and
its memory is the browser's. So these runs are of kind `browser`, on a device
named for the browser (`Apple M3 Pro · Chrome 154`, `EVR-AL00 · Chrome 154`),
and the dashboard shows them beside the native comparison, not in place of
it. Each publish drops from `perf-data` the earlier browser runs of any
other version than the latest run of that browser on that machine the
dashboard can show (both starts kept, a launch measured), and publishes no
such run that comes late (`scripts/perf/publish.py --prune` drops them
without a new run).
`build_apps.sh browser DIR` makes `DIR/APP/index.html`:

| App | In the browser |
| --- | --- |
| `cranpose` | `cranpose-app` with `--features web`, on wgpu: WebGPU where the browser has it, WebGL2 where not (`?backend=gl` or `?backend=webgpu` forces one), the query string read as its launch arguments |
| `compose` | `compose-browser-app`: Compose Multiplatform compiled to Kotlin/Wasm, the composables of `shared-compose`, drawn by Skia |
| `flutter` | `flutter build web --wasm`: skwasm, and the JavaScript build for a browser without WasmGC |
| `egui` | eframe on glow, which is WebGL2 there; no AccessKit tree to keep |
| `slint` | FemtoVG on WebGL2: Skia does not run in a browser |
| `iced` | wgpu: WebGPU where the browser has it, WebGL2 where not |
| `dioxus` | the web renderer, which patches the DOM directly instead of sending the patches to a webview |
| `avalonia` | `avalonia-app/Browser`: Avalonia on Skia, compiled ahead of time to WebAssembly |
| `web` | the plain page of DOM and CSS, which every other app is held to |

GPUI, Xilem, Rune, BUI, FerroUI, zgui, Fyne, Tauri and the native toolkits have no browser target, and
React Native, Lynx, NativeScript, MAUI and Views are not pages. Every page
takes its tier and freeze frame from the query string, `?tier=12&freeze=120`,
and logs its `PERF` lines on the console. `browser.py` serves the pages, and
puts one script in each page's head that forwards those lines to the server,
because Chrome on a phone logs a page's console nowhere a harness can read.
The script also reports the page itself: its visibility at its start and at
each change, each lost or restored WebGL context and each lost WebGPU device,
and once a second a beat with the page's clock, its last frame request and
since when it waits for a frame.
Each leg of a page keeps them with its console errors and uncaught errors as
`page`: the seconds after the start command at which each arrived up to the
leg's end, and when
the page last asked for a frame. `frameworks.py` measures a leg once more when
its page was hidden after it was shown, or `stalled`: the browser never
answered a frame request of a shown page, which had waited for more than 2 s at
the leg's end while the page's timers ran. The first leg is `disturbed`: it
stays in the run, out of the medians. A page that stalls at its second attempt
too, waits for a slow frame, stops drawing while shown, or loses its GPU device
after its first frame, is measured as it drew.

`desktop.py --browser DIR` opens each page in its own Chrome app window, as
it opens the plain page, and counts frames, CPU, memory and clocks as for any
desktop app: the browser, its renderer and its GPU process are the app.
`frameworks.py --browser DIR` opens each in Chrome on the phone over `adb
reverse`, takes its frames from Chrome's page surface
(`com.android.chrome/ChromeChildSurface#0`) and sums the CPU and memory of
every Chrome process. A page that fails to start leaves its legs out and the
run goes on, as a dash in the dashboard.

Chrome on the M3 Pro measures Gauntlet at tier 16 and Still Wall at tier 20.
Chrome on the Mate measures Gauntlet at tiers 8 and 10. The phone reports the second tier as `gauntlet-tier-10`.

### On Linux, with MangoHud

`linux.py` runs every desktop app that builds on Linux on the machine's X
display, one at a time, at Linux's tiers (Gauntlet tier 12, Still Wall tier 20,
Patchwork tier 11), and MangoHud counts each present of the app from outside it.
One recipe builds the apps and measures them on any Linux machine with MangoHud
installed (the distribution's `mangohud` package):

```bash
just perf-linux benchmarks/compose-vs-cranpose/results/linux
```

The Linux tiers hold the fastest framework of each screen at most about 85% of
the display's refresh (170 fps on `samarch-1`'s 200 Hz DP-1), so the rates of
the frameworks differ. The fastest framework at a tier sets the choice,
whichever framework it is. The second start of each leg, 1280 x 820, 10 s,
Vulkan FIFO / GL swap interval 1; the rows of Gauntlet tier 11 and Patchwork
tier 9 are the nightly of 2026-12-05, the others probes on `samarch-1`:

| Layout | Tier | Fastest framework fps | Next framework fps |
| --- | ---: | --- | --- |
| `gauntlet` | 11 | Cranpose 194.3 | egui 122.8 |
| `gauntlet` | **12** | **Cranpose 152.3** | egui 82.8 |
| `patchwork` | 9 | Cranpose 196.8 | Makepad 194.6 |
| `patchwork` | 10 | Makepad 183.3 | Cranpose 182.4 |
| `patchwork` | **11** | **Cranpose 151.4** | Makepad 150.5 |

Still Wall stays at tier 20, the largest tier. Vizia (194.1 fps) and Freya
(193.7 fps) draw the tiles into one image and show that image each frame, so
their rate does not follow the tile count. A tier above 20 would not move them
below the refresh.

`build_apps.sh linux` builds the apps and writes why each other app did not
build into `linux-unbuilt.txt`; each such app stays a subject of the run, its
reason the failure of each of its starts, and the dashboard shows the reason
in its row. Skjár's app needs Odin's compiler: `skjar-app/build.sh` builds it
from source at the tag it pins, with the newest LLVM from 17 to 22 on the
machine. The build cache keeps the compiler.
`cranpose-build` links Cranpose's Linux app, as the
[guide](../../docs/guide.md#get-the-optimizations-of-the-measured-apps) builds a
Linux release. `build_apps.sh` installs the release of the tool that it names.
Each app starts as `mangohud APP`, as MangoHud's README starts any app:
MangoHud's Vulkan layer attaches to a Vulkan app and its OpenGL hooks to a GL
one, and each leg records which one attached (`mangohud_attach`), which
graphics APIs the app's processes loaded (`graphics_api`), and the subject's
observed present mode (`present_mode`, derived only from the app's own log or
MangoHud's present cadence — `Vulkan FIFO`, `vsync`, `no vsync`, `CPU`, or
`unverified` — shown beside each bar on the dashboard). MangoHud takes its
requested settings from `MANGOHUD_CONFIG` alone: its HUD hidden (`no_display`),
a log row for each frame (`log_interval=0`), and one requested present setting
recorded in the run's protocol (never copied as a leg's observed mode). By
default (`--presents vsync`), every screen requests the display's refresh
(`vsync=3`, Vulkan FIFO, and `gl_vsync=1`, GL swap interval 1) as the
headline screens `gauntlet`, `wall` and `patchwork`. No-wait legs remain
available on demand via `--presents uncapped` (`vsync=1`, Vulkan IMMEDIATE, and
`gl_vsync=0`, named `gauntlet-uncapped`, `wall-uncapped`, `patchwork-uncapped`).
Present-mode audit of the frameworks that previously drew past 200 fps under
uncapped legs: `freya` (`freya-winit` 0.5.4) requests `PresentModeKHR::FIFO` on
X11 Vulkan and `SwapInterval::Wait(1)` on GL; `floem` (`floem_vello_renderer`
0.2.0) requests `wgpu::PresentMode::Fifo`; `vizia` (`vizia_winit` 0.4.0)
defaults `vsync = true` in `WindowDescription` while commenting out
`set_swap_interval`, so GL swap interval 1 is held by Mesa's default and
MangoHud's `gl_vsync=1`. Under `--presents vsync`, every Linux subject stays at
or below the 200 Hz display refresh rate. The protocol names each setting's
screens and the display's mode by xrandr, and the dashboard shows both. The
recipe and `.github/workflows/perf-linux.yml` measure each launch for 10 s from
its start with vsync every night, the same span for every app, and the dashboard
names it. The harness takes samarch-1's host lock for about seven minutes of
apps at a time, each on all its screens, so CI jobs on the host take it between
those turns. It takes the pictures beside CI jobs after the last app. Every
toolkit draws at a scale of 1, so each window
is 1280 x 820 pixels whatever DPI the X server's resources name: the harness
gives each toolkit its own switch (`SCALE_ONE`), and before each leg it turns
the monitor on and starts the X server's idle time again, as a key press
would, so power management does not darken it in a run. Because
frames above the display's refresh never reach the screen, each leg also
computes **`shown_fps`** (each second's frames capped at the display's refresh
rate from `xrandr`, from the first frame on) as the dashboard's headline, with
drawn `fps`, MangoHud's present rate, and the subject's present mode beside it,
plus **`cpu_ms_per_frame`**
(all threads of the app and the X server) and **`gpu_ms_per_frame`** (from
Linux DRM fdinfo `drm-engine-render`) as the per-frame cost across every
subject. A time depends on the clock that the CPU picks. A light screen ran at
0.75 GHz in one run and at 3 GHz in the next, and its frames took 1.5 and 0.6 ms.
So `cpu_counters.py` also counts the cycles and the instructions of the app and
of all it starts, without the kernel and the X server
(`cpu_mcycles_per_frame` and `cpu_minstructions_per_frame`, in millions). The
instructions repeat to about 1 %. MangoHud
0.8.4 starts no log by itself while its HUD is hidden, so the harness starts
it through MangoHud's control socket (`control=mangohud-%p`, `:logging=1;`)
the moment the app opens it; `mangohud_from_s` says when its first row came.

**What a frame is.** A present can show a picture the app showed before. Each
app writes a line for every frame it moves on to (`PERF update K`, with
`PERF_UPDATES` set: `perf_data::updates` in the Rust apps), and the harness
stamps each as it reads it. `fps` and `fps_by_second` count those updates from
the launch, as the harness on a Mac counts the pictures that changed;
`mangohud_fps` and `mangohud_fps_by_second` count MangoHud's presents over the
same span. Over the span both cover, a leg whose presents outnumber its
updates by more than two frames and 1% is marked `presents_exceed_updates`,
one whose updates outnumber its presents so is marked
`updates_exceed_presents`, and the dashboard shows the mark with the rate of
the updates beside MangoHud's. A leg whose presents show them held to the
display's refresh (the app's log names Vulkan FIFO or GL swap interval 1, or
MangoHud's presents keep the refresh's rate and period), drawn on the GPU or
the CPU, and whose updates before MangoHud's first row outnumber the
refreshes in that span is marked `updates_exceed_presents` too, as such a
display shows at most one frame a refresh; a leg whose pacing is unverified
is not. A page (Chrome, Electron, Tauri) gives each
frame to `window.__perfUpdate`; the script the harness's server adds to the
page sends them once a second at the page's clock, which the harness puts on
its own by the least gap between a report's arrival and its clock, and a
page's leg waits for the report that holds its last frame. A start whose legs
MangoHud logged no present of says what MangoHud did in the app's processes
(`no_presents`: a hook loaded, or none), and the dashboard shows it beside the
app's rate. Each leg records the time the GPU's render engine worked for the
app's processes (`gpu_render_ms`, by the DRM fdinfo of their `/dev/dri`
files); a leg with none, or whose MangoHud log names a software renderer
(llvmpipe, lavapipe) as its GPU, is marked `drawn_on_cpu`, and the dashboard
says so beside the rates of a start whose legs all are. The raw log of
every leg is kept gzipped beside the run on the `perf-data` branch, under
`mangohud/`, and the dashboard links it.

Before each first start the harness removes what the apps keep in the user's
cache, config and data folders (`APP_STATE`), and Mesa's shader cache and
Chrome's profile, which sit in a folder of each app's own. It also reads the
app's files into the page cache, where an install leaves them. A first start is
the app's first after its install. The window is 1280 x 820
(`DESKTOP_WINDOW`); each leg records the window's size as the window manager
left it, marked `window_mismatch` when it differs or nothing could read it.
A display whose GPU
drives no connected output scans nothing out: every leg is then marked
`no_scanout` and `perf-publish` refuses the run. On such a screen the X server
paces FIFO presents at one a second, while IMMEDIATE presents run at the
app's own pace.

After its measured legs each subject shows each screen once more, stopped on
frame 10, and `pictures.py` holds its window to Compose's by `parity.py`'s
tile comparison, each way (`--no-pictures` leaves this out). The run keeps the
percent of changed tiles of each subject (`pictures` of its screen), and the
Performance tab marks a subject past 2% under its name, and one with no
comparison: its numbers belong to another picture. `pictures/SCREEN` in the
run's output holds each window whole, and at half its size as WebP with the
changed tiles marked; `publish.py` puts the latter on the `perf-data` branch,
and the tab shows them under the bars, beside Compose's.

### Why each audited subject reads what it does

Each slow or unusual Linux/macOS subject was audited against its framework's
own API and profiled on Apple M3 Pro (`sample`) and `samarch-1` (Intel UHD 730,
Linux MangoHud / Chrome trace / DRM `fdinfo`):

- **GPUI** (`gpui-pre`, Blade Vulkan / Metal): M3 Pro `sample` top frames are
  `gpui::bounds_tree::BoundsTree::<ScaledPixels>::insert` (`3,387` samples on
  `wall:20`, `3,190` on `patchwork:17`, `1,083` on `gauntlet:16`),
  `taffy::compute::flexbox`, and `gpui::elements::div::Interactivity::paint`.
  Caching unchanged patchwork subtrees raised `patchwork:9` on Linux by
  `+20.7%` (`24.1 -> 29.1 fps`) and `patchwork:17` on M3 Pro (`2.4 -> 2.9 fps`).
  On `wall:20`, GPUI still inserts every visible tile into `BoundsTree` and
  runs `taffy` + paint each frame (>1 s/f on Intel UHD 730, so MangoHud logs no
  present inside a 10 s leg after `:logging=1;`; the harness update count
  stays).
- **zgui** (`zgui`, Vello / wgpu): M3 Pro `sample` top frames are
  `zgui_dom::arena::store::DocumentStore::try_core` (`1,092 -> 663` samples),
  `core::slice::sort::unstable::quicksort<(Key, Fragment)>` (`987 -> 574`),
  `PaintChunksBudget::evict` (`626 -> 375`),
  `zgui_scene::order::tree::BoundsTree::{max_intersecting, insert_leaf}`, and
  `cephal::compute::{compute_child_layout, compute_flexbox_layout}`. Moving
  inline tile styles to stylesheet classes cut `wall:20` memory by `545–584 MB`
  and improved `patchwork` (`+6.4%` Linux, `+15.4%` M3 Pro first start). On
  Linux `wall:20`, each frame still takes ~4.3 s on Intel UHD 730, so MangoHud
  logs 0 presents in a 10 s leg and the harness update count stays.
- **Web and Electron (Chrome / Chromium)**: CSS containment (`contain: strict`)
  and a sibling cursor element sped up `wall:20` by `2.82x–2.94x` on Linux
  (`5.3 -> 15.6 fps`, CPU `-69.9%`, GPU `-74.6%`) and `2.84x–2.88x` on M3 Pro
  (`11.2 -> 32.3 fps`). On heavy `gauntlet` (tier 16 on Linux), Chrome logs
  roughly two MangoHud presents per page update (`25` vs `12`): a startup
  trace on `samarch-1` recorded `104` `Display::DrawAndSwap`
  (`VizCompositorThread`) and `103` `NativeViewGLSurfaceEGL:RealSwapBuffers`
  (`CrGpuMain`) for `53` `FireAnimationFrame` (`CrRendererMain`). Each ~30 ms
  main-thread `FireAnimationFrame` triggers one swap on commit and a second
  swap as async GPU tile rasterization finishes
  (`LayerTreeHostImpl::NotifyTileStateChanged`, `430`
  `GpuRasterBuffer::Playback` tasks) without advancing frame index `k`. The
  Linux dashboard therefore ranks bars by update-based `shown_fps`, never raw
  MangoHud presents.
- **Dioxus and Tauri (WebKitGTK 4.1 on Linux)**: `libMangoHud_opengl.so` and
  `libMangoHud_shim.so` load in both the host GTK process and
  `WebKitWebProcess` (Intel GPU renders actively via `dri_gbm.so`, e.g.,
  `drm-engine-render = 11,480 ms`), yet 0 MangoHud presents are logged because
  `WebKitWebProcess` draws into offscreen GBM/DMA-BUF buffers handed off to
  GTK3 without calling a hooked `eglSwapBuffers` or `glXSwapBuffers`. Neither
  `WEBKIT_DISABLE_DMABUF_RENDERER=1` (falls back to CPU, `drm_ms = 0.0`) nor
  `WEBKIT_DISABLE_COMPOSITING_MODE=1` (stays on `dri_gbm.so`) produces a hooked
  swap; the harness update count stands as the rate.
- **BUI** (`blenderui 0.6.0`): `bui-app` passes `.gpu(true)`, enabling BUI's
  OpenGL 3.3 core backend (`csrc/gpu/intern/gpu_gl.c`) on Linux/X11 with full
  MangoHud presents (`23.8` / `1.8` / `57.0 fps` on `gauntlet:11` / `wall:20` /
  `patchwork:9`). On macOS Cocoa (`kit_window_cocoa.m`), `blenderui-sys`
  ignores `.gpu(true)` and rasterizes on the CPU.
- **Makepad** (`makepad-widgets 1.0.0`): `makepad-platform-1.0.0` loads
  `libEGL.so` via `dlopen(RTLD_LOCAL)` without a `DT_NEEDED` entry, so
  MangoHud's `inject_egl.cpp` fails `RTLD_NEXT` lookup of `eglGetProcAddress`
  and returns `NULL` for `eglGetPlatformDisplayEXT`. `makepad-app/build.rs`
  links `-Wl,--no-as-needed -lEGL -Wl,--as-needed` on Linux so EGL resolves in
  global scope after `LD_PRELOAD` MangoHud (`98.6` / `155.3` / `194.1 fps` on
  Linux).
- **iced and rune**: M3 Pro `sample` shows `iced` spending top time in
  `iced_wgpu::text::prepare` (`484` samples), `iced_core::overlay::from_children`
  (`311`), and `cosmic_text`/`cryoglyph` LRU glyph cache lookups (`252 + 240`),
  rebuilding text/overlay work per frame on `wall:20`. `rune` spends top time
  in `rune::runtime::build::Runtime::<Wall>::build` (`2,072` samples),
  `step_motion` (`391`), and `rune_motion::scene::Scene::present_dirty` (`112`),
  re-running the view build pass each frame (`6–8 fps` on `wall:20`).
- **Compose Desktop (Skiko)**: plain `mangohud` hooks Skiko's OpenGL/GLX swaps
  directly (`17.4` / `40.5 fps` on `gauntlet:11` / `patchwork:9`). On
  `wall:20`, a 35 s Linux probe proved it neither hangs nor panics: its first
  frame takes ~9.3 s (near the 10 s leg cap) before drawing at ~0.8–1.9 fps
  with active GPU render time and logged CSV presents. Multi-core CPU
  (`2.7–2.9` cores) reflects JVM JIT/GC plus Skiko traversal over dense trees.
- **Fyne** (`v2.8.3`, OpenGL): draws cleanly on `gauntlet:11` (`17.8 fps`) and
  `patchwork:9` (`38.0 fps`). On `wall:20`, a 35 s Linux probe confirmed active
  Intel GPU render work (`5,441.7 ms`) with no hang or panic — building and
  drawing 234,784 Go `canvas.Object` instances exceeds 35 s for the first frame.
- **Xilem** (`0.5` / `masonry_winit 0.5.0` / Vello `0.12` / wgpu `30.0.2`):
  draws `gauntlet:11` and `patchwork:9` on Linux, and `gauntlet:16`,
  `patchwork:17` and `wall:20` on macm3, where the wall's first frame comes at
  `8.7 s`. Vello's scene buffer of `wall:20` holds `201,326,592 B`, past
  wgpu's default `128 MiB` storage binding size, so the app asks for the
  adapter's limits (`WgpuLimits::Adapter`).
- **Avalonia, Flutter, and Freya**: `avalonia` (Skia / OpenGL) and `flutter`
  (Impeller OpenGL ES on Linux) log full MangoHud presents on `gauntlet:11` and
  `patchwork:9`; on `wall:20` their slow frame times (`0.1–0.2 fps`) yield 0
  presents within a 10 s leg after `:logging=1;`, so harness update counts
  stay. `freya` caches static wall tiles in an offscreen Skia layer
  (`193.9 fps` on `wall:20`) and repaints live components per frame on
  `gauntlet:11` (`27.7 fps`) and `patchwork:9` (`44.3 fps`).

### A start without a window

The `first_screen` bench of `cranpose-app` does what the app does between its
launch and its first frame, with no window and no GPU: it composes the wall
at tier 20, or the gauntlet at tier 16 with `-- --scenario=gauntlet`, lays it out,
builds its scene and the first frame's packet. It prints the start's time and
allocations, then the time of a few frames after it. Under callgrind it
counts the instructions of the start or of the frames after it; its doc
comment names the functions to collect.

```bash
cd benchmarks/compose-vs-cranpose/cranpose-app
cargo bench --bench first_screen --no-default-features --features renderer-wgpu
```

## Findings

What the comparisons find is filed as issues, not kept here. Re-run
`measure.py` to check a fix; reports stay out of the repository.
