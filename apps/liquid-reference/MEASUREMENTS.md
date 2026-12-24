# Floating tab bar measurements

GPU timing correction: the asynchronous query-lifetime defect documented in the `floating30` section invalidates the earlier Metal timestamp performance comparisons below, including `structure29`. Their raw numbers remain as historical diagnostics, not evidence of speedup, regression or performance acceptance. Geometry, pixels, pass counts and CPU allocation checks are separate from this defect.

## Control animation continuation, 2026-10-01

The continuous control captures use a dedicated iPhone 17 Pro simulator, iOS 27.0 build 24A434, at 402 × 874 points and 3× scale. Slider, toggle and segmented recordings include contact, three drag legs, a stationary hold and release. Source images and delivered event times are retained independently; the comparison does not interpolate, register or discard source frames. Native layer geometry is sampled separately from the recorded video. These measurements do not establish physical-display FPS.

The native contact fixture contains 214 size/white-fill samples and the shape fixture contains 827 geometry samples. Cranpose now uses separate geometry and material springs, shared control deformation, the measured held dimensions and a capsule for segmented selection. Release starts on pointer-up; the toggle no longer retains its glass for 400 ms before fading. Its held track keeps the committed color, and the white thumb is restored by the 333 ms robot checkpoint. Geometry is sized for the deformation envelope without growing the runtime shader bounds each frame.

The original contact calibration has size RMS below 0.76 pt for all six component/phase combinations. A fresh native capture is held out: toggle press/release RMS is 0.270/0.611 pt, segmented is 0.456/0.178 pt, and slider release is 0.571 pt. Slider press remains outside the original 1.1 pt / 0.06 white-opacity limits: 1.457 pt size RMS, 5.067 pt maximum and 0.081 white-opacity RMS. These are analytical spring replays against native presentation geometry, not measurements of the full composed Cranpose image. The independent recordings retain the disagreement.

The seekbar uses a relative drag from its initial value after a signed 10 pt threshold, divided by the full 300 pt track width. Its held values on the 201 → 280 → 122 → 280 pt route are 0.73, 0.203333 and 0.73. Empty-track touches and drags leave the native value and thumb unchanged. Cranpose now follows those behaviors and streams the native-style release instead of stopping at pointer-up. Robot regressions first reproduced a 52% value below the threshold, a 73% stopped release instead of 86%, and a track touch jumping to 20% instead of staying at 50%.

Six native releases retain all 720 sampled values, including a reverse route and two slow releases that do not fling. Public UIPanGestureRecognizer instrumentation confirms the last velocity survives a stationary hold and weights the previous and latest movement intervals by 0.8 and 0.2. The measured destination is the held value plus 0.099 seconds of normalized velocity; the fast capture ends at 0.861533284, against a predicted 0.861533310. The release spring has angular frequency 5π, critical damping and about 18–20 ms onset delay. The current 100 pt/s fling cutoff lies between measured non-flinging 80 pt/s and flinging 112 pt/s captures; the exact boundary is not established. The replay gate requires less than 0.75 pt RMS and 2 pt maximum position error in every capture. These are bound-value replays, not full-image parity.

The final slider, toggle and segmented comparisons retain 917, 938 and 931 paired steps. Candidate source-frame gaps are 41.7, 25.0 and 21.7 ms; native gaps are 50.0, 55.0 and 40.0 ms. These recording intervals do not establish production frame rate or resolve the earlier 223/108 ms seekbar recordings. Toggle track color timing and spatial fill, complete lens optics and native symbol outlines remain unmatched.

The final reversed seekbar recording exposes an input-timing gap: Cranpose settles near 0.49645, while the native holdout settles at 0.469973. The final delivered movement intervals are 34 and 16 ms after conversion to the available integer clock, producing −111.76 pt/s instead of the native −192 pt/s. The pinned winit 0.31.0-beta.3 touch payload has no platform timestamp, and Cranpose's iOS path therefore supplies none; the slider falls back to its delivery clock. The measured release solver passes when given native velocity, but actual iOS release parity remains incomplete when input delivery timing differs. Both recordings and their original inputs are retained; no trajectory adjustment or spring retuning hides this discrepancy.

The verified iOS 27 bottom-bar reversal now has a separate strict composed-geometry audit: 313 frames, a 1 pt RMS and 3 pt maximum acceptance target. The current result is 2.435 pt RMS and 8.244 pt maximum. The older unversioned trace deforms in the opposite direction on a fast leftward drag. Both references remain intact; simulator-only spring fits regress the physical iOS 27 routes, so those fits were not adopted. Ten explicit native parity audits remain unmet.

The first animation candidate added an unnecessary pass by combining toggle material activity with a separate layer-opacity animation. Toggle now fades through material activity alone. Its direct backdrop remains independent of foreground alpha, preserving live foreground caching and the declared backdrop sample domain. The renderer skips zero-opacity source-over foreground effects and their descendants; destructive blending and primitive-alpha modulation retain their distinct semantics. Regressions cover pixels, nested backdrop opacity, zero shader/blur work and the real scrolling page's pass budget. Cached and uncached scrolling frames remain byte-identical.

Eight alternating ABAB/BABA runs on the shared M3 Pro compare immutable executables against the previous final-15 candidate. The intermediate candidate measured 2.6385 ms GPU busy span against 2.5750 ms, a 2.5% regression. Candidate 26 measured 2.4850 ms against 2.5695 ms but failed the full suite's backdrop caching and sample-domain contracts; its generic backdrop-opacity wrapping was rejected. Its 3.3% reduction is not a result for the corrected implementation. Each run has five steady 60-frame windows after warmup. Shared-host timestamp spans are not exclusive-host or physical-display FPS results.

The full suite also caught the segmented lens requesting frames beyond the existing 240-frame idle limit. Shape springs now stop at 0.0001 strain and 0.001 strain/second, with relaxed speed snapped to zero below 0.01 pt/s. For a 120 pt lens, the position threshold is 0.012 pt. The original idle regression passes without changing its time or rest-pose assertions and is included in `test-liquid-motion`.

The continuation passes the Liquid suite, all five motion robots, 61 renderer composition regressions, 21 vibrancy regressions, four transparent-layer regressions, workspace lint and the capture-tool tests. Simulator XCTest captures validate execution and preserve every frame; their success does not assert native motion or pixel equality. First-use recording gaps remain in the evidence separately from repeat captures.

Motion reference: physical iPhone 17 Pro Max, iOS 27.0 (24A435), 440×956 points at 3× scale, light mode, 8-point rainbow checkerboard. The Swift app uses the system `TabView`. Geometry is recorded every 8.334 ms through a ProMotion display link; XCTest video supplies original 30 fps pixel frames. These are different sampling rates. The optical probe fixtures below identify their iOS 26.5 simulator source separately and do not establish iOS 27 pixel parity. Build inventories, resolved dependencies, installed hashes, result bundles and recording clocks accompany each comparison.

## Physical comparison and validation

`target/liquid52-frame-comparison/index.html` contains the installed Cranpose 52 and native iOS 27 comparison at 25%. Its continuous left → right → left recording retains all 180 native and 179 Cranpose source frames as 359 paired steps, from 245 ms before contact through 5.722 s after contact. The slow playback has exactly 359 encoded frames. No source frame is dropped at either touch transition. The native and Cranpose movie-clock residuals at the 95th percentile are 7.667 and 2.334 ms. These original 30 fps captures do not resolve every 8.334 ms geometry sample.

The installed signed Cranpose binary is `5ec7865f97583b34ba395e9547e8195483293e611e190b77b744aed09f015e94`, built from main `c4d35b41190fe2741aa21807c17093583ffff4ef` and source inventory `724cac6c59ae329b4a842232bcbd29e794e6050f848893d32e3c1012894e0863`. `target/liquid-candidate52-device-app` retains the full immutable source inventory, resolved dependency graph, unsigned and signed hashes, build log and installation result. The physical Swift inspector passes stepping around touch-down/up and playback with the same 359 pairs in `target/liquid55-native-inspector.xcresult`.

Native and Cranpose continuous-route UI tests pass independently at 0/25/50/100 percent. The Cranpose live buttons also pass, leaving its theme at 25%. `target/liquid53-native-restore-25.xcresult` verifies that the phone's system preference is restored to 25%. `target/liquid52-tint-matrix.png` compares all four held states. Capture and control success establish coverage, not material equality: the 100% Cranpose pane still has substantially more spatial color variation. At 25%, a fixed 17,728-pixel bare-pane mask has RGB RMS error 10.918/255; it excludes the lens, icons and captions and is not a full-component error score.

The dense shape replay checks 4,397 native geometry samples across eight routes. `target/liquid47-shape-response/validation.png` includes all samples; `target/liquid50-contact-microframes.png` isolates touch transitions. These plots replay the shape solver with measured native lens centers and must not be described as captured Cranpose pixels or a validation of the complete pointer-following component. Slow-drag amplitude, the release rebound and timed position still differ. The full composed shape acceptance test remains unresolved; pixel parity is not established.

Local validation passes 158 liquid unit tests, 33 liquid integration tests, 246 graphics unit tests, seven graphics integration tests, one graphics doc test and 32 Python tool tests. The shipped iOS feature passes `just clippy-ios` without warnings and the signed release build succeeds. Four existing dead-code warnings appear only in the isolated liquid test configuration. Format, spelling, complexity and duplication gates pass. No CI result or production physical-display performance is claimed.

## Native structure and geometry

The trace uses public `UIView` and `CALayer` APIs with a consistent presentation tree. Runtime private class names identify observed layers; they do not reveal Apple's shader code. Undefined corner radii remain explicit `NaN` values.

| Property | Native observation / implemented target |
| --- | --- |
| Resting outer bar | `(21, 873, 398, 62)` pt |
| Resting cells | 104.5×54 pt; allocation plus 7 pt, 4 pt vertical inset |
| Horizontal pitch | 95.167 pt; adjacent cell bounds overlap |
| Cell centers | 77.25, 172.417, 267.583, 362.75 pt |
| Held outer scale | 412.14 / 398, centered vertically |
| Full-drag bar deformation | +2.63 pt width, −0.453 pt height, ±2.756 pt horizontal translation |
| Raised selection before bar transform | 120.5×70 pt |
| Base caption | System medium, 10 pt |
| Lens caption copy | System semibold, 10 pt |
| Symbol configuration | 18 pt, medium, large symbol scale |

Native selection content includes separate backdrop, SDF and portal layers, with independent icon and label copies. The reference fixture exports resolved native symbol templates, including their preferred symbol configuration. Cranpose uses those images and their measured subpixel offsets. The native font export reports `opsz=17` and `wght=510` for medium captions, and `wght=590` for semibold captions. The fixture registers those coordinates for measurement, GPOS kerning, rasterization and cache identity. The prior font defaults were optical size 28 and weights 500/600. A shared lossless screenshot regression failed at a 31.333 pt Browse caption width, then passed at the native 34.333 pt width after the axis correction. Caption baselines already matched.

## Motion model

The continuous route holds Account for 0.8 s, slides left → right → left at 1,000 / 250 / 1,000 pt/s, holds for 1.2 s, then releases and records two seconds of settling. Native captures verify Tint Amount at 0%, 25%, 50% and 100%. Four separate fast/slow directional routes provide additional validation. The regression retains 4,397 geometry samples, including touch-down and release; raw recordings retain the first frame even when UIKit has not created a measurable selection layer.

For a spring, `x″ + 2ζ√k x′ + kx = k target`. Cranpose follows the pointer with ζ = 0.85 and k = 650. Contact growth uses ζ = 1, k = 600; release uses ζ = 1, k = 650 and an 8 ms delay. The enclosing surface uses ζ = 0.65, k = 500 and a 16 ms delay. Geometry scales use measured point inflation rather than a ratio tied to the simulator width.

The shape response uses a relaxing speed state `r′ = λ(|v| − r)` and independent damped width/height modes with forcing `a r + b r′`. This keeps inertial strain when a drag stops and produces the same stretch for either travel direction. Width parameters `(ζ, k, λ, a, b)` are `(0.430087, 164.807, 6.059487, 0.00001663016, 0.00004602218)`; height uses `(0.38644, 198.37253, 3.179867, −0.00008953011, −0.00008536202)`. These identify an approximate response, not Apple's internal solver. Position is measured relative to the enclosing surface so a common translation cannot become a strain impulse. Elastic deformation remains independent of touch activity: releasing the finger changes the base size and material, but must not multiply away the spring tail. The release regression fails when that activity multiplier is restored. The resting hierarchy and active UIKit wrapper require different layer identities; both are followed through every frame.

The 25% reversal is the calibration route. The remaining tint levels and independent directional routes are validation data. The response regression requires per-axis strain RMS below 0.025 and verifies both stretch and compression. Removing the inertial term fails it; reversing the trajectory preserves the shape. This is not a pixel-perfect tolerance. Slow-drag amplitude, contact bounce and release bounce still differ; shape-only replay also does not establish parity of the complete pointer-following component.

## Tint amount

`GlassTintAmount::from_percent` accepts finite values in 0…100. `LiquidThemeSpec::glass_tint_amount` supplies the floating navigation surface, with 25% as the default; `Glass::tint_amount` configures a material directly. The setting blends sharp and blurred backdrop samples and never changes the opacity of the entire widget. The reference application accepts `REFERENCE_MATERIAL_PROFILE` for repeatable runs.

On the physical iOS 27 reference, the pane's blur-fill radius stays at 8 pt, while normal blend opacity is 0 / 0.25 / 0.5 / 1, lighten opacity is 0.675 / 0.7875 / 0.9 / 0.9, and white face tint alpha is 0 / 0.1 / 0.2 / 0.5. The shader uses a separate blur substrate to retain the sharp source. These filter values explain the missing checkerboard detail under a whole-pane Gaussian blur. Full light/dark and arbitrary-background calibration remains required; matching filter inputs alone does not prove equal output pixels.

## Optical model

The raised lens uses sequential refraction and spectral filtering measured with native optical probes. Complete pixel parity remains unmet: pane adaptation, contour precision and timed interaction still differ. Probe agreement must accompany shader property tests.

The broad surface and moving lens need different projections. Along a straight edge, native refraction preserves the background coordinate parallel to that edge. A radial projection toward the bar's center changes that coordinate and cannot reproduce the checkerboard's repeated chevrons.

The iOS 27 physical pane displacement is `−31 n F(z, 15.5)`, where n is the outward SDF normal, z is inward depth, and F is the circular profile below. Reach and depth are independent material parameters and remain fixed in screen points while the bar grows. Eight 128-point and eight 32-point quadrature captures on the iPhone 17 Pro Max isolate this field with blur, blur-fill, tint and shadow disabled. The 32-point phase is unwrapped using the separately measured 128-point phase, without using the shader prediction. The 44-sample GPU regression covers all four cardinal boundaries with a 0.14-point measurement tolerance. At depth 1.166667 points on the left cap, native displacement is 19.240656 points inward; the depth-coupled implementation gave 30.720982. Native filter values independently report inward reach 31 and depth 15.5. The earlier 26-sample fixture retains its explicit 49.6-point reach. These displacement tolerances do not establish pixel equality of the composed material. The native capture hashes and settled screenshot geometry are recorded in `native_pane_transmission_ios27.json`.

The batched Gaussian path formerly multiplied the already physical blur radius by display density again. The renderer now consumes that radius in pixels, matching the direct effect path. A GPU regression compares 2× and 3× captures against the CPU kernel.

A GPU regression checks preservation of tangential stripe positions at both straight edges. The radial counterexample displaced 20 sampled pixels; the normal model displaced zero. General and specialized normal-projection shaders produce identical captured pixels. The new projection is explicit, leaving other materials on their existing projection.

The raised rim uses `GlassRefraction::EdgeLens`. Native filter archives and isolated displacement captures identify two sequential passes. Define `F(z, h) = 1 − sqrt(1 − clamp(1 − z/h, 0, 1)²)`, with inward depth z. The inner pass displaces −17.5 pt over height 7 pt. The earlier backdrop pass displaces +9 pt over height 36 pt and must be evaluated at the position reached by the inner pass. Its gradient has native ovalization 0.5. Optical distances inherit the enclosing bar transform; baking the transform into the silhouette dimensions alone does not reproduce this mapping.

The isolated native `glassBackground` quadrature capture confirms the inner law directly. At the right cap, depths 1.059, 2.059, 3.059, 4.059 and 5.059 pt give measured displacements −8.697, −5.473, −3.331, −1.867 and −0.867 pt. The transformed circular law gives −8.737, −5.508, −3.365, −1.873 and −0.864 pt. The former fitted cubic has been removed. The inner warp remains active within one point of the edge: a native sample 0.393 pt inside moves −12.071 pt. The filter’s separately named refraction-opacity distances do not gate this inner warp. Each pass renders an intermediate image; the next pass samples that image with bilinear filtering. Fusing the displacement coordinates skipped those intermediate resamples and produced a blue tip of 130/255 instead of the native 116/255. The separated stages produce 113/255 in that probe. The lens contour uses a capsule with a smoothed straight-to-arc transition; its transition span is limited by the straight segment length. A gradient correction keeps its near-edge distances consistent. The contour remains an approximation.

The native `glassForeground` pass has seven fixed taps i = −3…3. The RGB weights are `max(i, 0)/6`, `max(3 − |i|, 0)/9`, and `max(−i, 0)/6`. The filtered color blends with the preceding image with opacity `clamp(1 − z/14 pt, 0, 1)`; the tap spacing does not shrink with that opacity. Step captures measure a horizontal scale of 4.09435 physical pixels at the held 3× surface. The vertical scale is 0.8088 of the horizontal scale. With normal n, the sampling direction is `(n.y − tan(15°) n.x, 0.8088 (n.x + tan(15°) n.y))`. These scale factors are measured at the reference geometry; their dependence on other component sizes remains to be identified.

The contact-state kernel captures in `target/liquid-native-contact-kernel-3` hold the native geometry fixed and interpolate its filter parameters at activity q = 0, 0.25, 0.5, 0.75 and 1. The spectrum rotates through `π/2 − 7πq/12`; signed spacing follows `−5 + 8.68421054q`. Opacity interpolates from q at the edge to `1 − q` at inward depth `14q`, then stays at that value until cutoff depth `38.888889q`. Thus early contact reverses both color order and the opacity slope. The ten captures share exactly the same native geometry; 420 RGB samples pass at 2/255 per channel. At this settled geometry, horizontal held tap spacing is 4.068 physical pixels and the vertical ratio is 0.8265. The earlier isolated filter captures were moved at one second, while their geometry was still changing. Isolation now waits until 1.5 seconds and capture publication until 1.75 seconds. The full composed held-rim regressions remain unchanged and pass.

Contact filter snapshots copy filter values before serialization. Archiving a live presentation tree during traversal advanced its inner layers by part of a frame and falsely suggested separate inner and outer animation progress. The corrected nine-time snapshot series, `target/liquid-native-contact-filters-3`, shows matching progress for both stages; capture durations are retained separately from the requested input times.


The horizontal step fixture is native `liquid-native-kernel-probes-2/probe-00.png`, SHA-256 `3d4b71304794e3893639921332251fcdf5eeee84880e6c9892232bd2530d60b2`, row 2357 and columns 981…1022. The vertical fixture is `probe-04.png`, SHA-256 `042b15fedf3f2ca5bf30e374b3c665a75efe70ce646b187ef245baa5e29f0415`, column 1167 and rows 2445…2486. Its signed distances and normals use the measured circular cap geometry, independently checked against the isolated native background quadrature captures. The vertical test also includes the three quarter-pixel step phases from `probe-05.png` through `probe-07.png`, including their measured edge gray levels 191, 127 and 63. The GPU regressions compare all 210 RGB samples with a 2/255 channel tolerance. Using equal horizontal and vertical spacing fails this check.

Native key/fill lighting is a separate pass. Its depth falloff is `clamp(1 − curvature × z/height, 0, 1)` with a cutoff at z = height; curvature is not a power exponent. Expanding the actual native highlight height to 20 pt provides dense samples of this law. The broad pane uses curvature 0.7 and fixed screen-space height 1 pt. The raised lens uses curvature 0.8 and height 1 pt scaled with the lens. The pane's holding-tone gain 0.97 fades in between depths 1/3 and 2/3 pt, followed by the measured global glow. Layer ablations verify this ordering and the composed pane-edge test checks eight native pixels within 1/255.

Adding an isolated content effect formerly changed the backdrop shader's fractional pixel coverage. `resolve_child_backdrop` now shares the same captured-backdrop resolver as the direct path. The regression failed at 257 pixels before that correction and passes afterward.

The native flat control is `probe-00.png`, SHA-256 `0ff4b1a76f64152227de5e72c328e03a1b81cc9183561f3009c45dec3a89d11d`. At x = 304, 310 and 334 pt, the last green-channel sample below 130/255 before the upper frosted face lies at y = 792.333, 793.000 and 793.000 pt. The corresponding lower join begins at 851.000, 850.667 and 850.667 pt. The composed 3× GPU test holds until its shape settles and requires all six coordinates within one pixel. Restoring the outward-only field fails at x = 310 pt (792 instead of 793). The new field passes; this guards the join direction and position, not total appearance.

The diagnostic fixture preloads each optical pattern before touch-down, restores Discover as the selected tab, then holds Account for 3.5 s. It publishes the native presentation geometry after 1.75 s; the collector takes a lossless simulator screenshot during the remaining hold and rejects screenshots crossing that capture interval. Two flat-gray controls, four quadrature phases at four horizontal and four vertical periods, and a held-out checkerboard produce 35 images. Native color separation can produce a colored rim from a grayscale source; color alone cannot establish a frozen backdrop.

The completed 35-image capture has zero variation in the recorded layer rectangles. Unobstructed source-pattern RMS error is at most 0.303/255. At native screen pixels `(954, 2466)` and `(1050, 2466)`, the 32 pt horizontal probe yields phase-equivalent source coordinates 318.062 and 350.062 pt. The central background is unscaled even though native icon view dimensions differ by exactly 1.16× between the base and raised copies. The Cranpose composed GPU regression initially sampled 320.968 pt at the first point. Removing background zoom and projecting the glyph alpha independently makes that regression pass. Both light and dark glyph paths use the independent projection.

At the clear top rim near `(334, 790)` pt, the horizontal 32 pt probe recovers red/green/blue source coordinates `(331.832, 334.191, 336.403)` pt. At the bottom near `(334, 854)` pt it recovers `(336.499, 334.136, 331.769)` pt. This sideways color separation changes sign between the two edges; scaling only the normal refraction ray cannot explain it. The seven-tap model accounts for this direction change; complete curved-rim equality remains unmet.

The frosted pane's response also contains a shared color contribution. A spatial complex fit along its central straight section gives local gains approximately 0.293, 0.289, 0.248 and 0.017 at horizontal periods 512, 128, 32 and 8 pt. The 512 pt response additionally contains a nearly constant complex term of magnitude 0.098. A single blurred lookup is insufficient to explain that response. These measurements identify separate contributions; they do not yet identify the native averaging kernel or validate a replacement material.

The archived native pane filter explains the missing adaptive contribution. For the flat 0.35 probe its black and white endpoints are 0.20483869 and 0.80483866, with white fill alpha 0.57258070. At flat 0.65 these are 0.52741933, 1.03 and 0.41129032. The transfer `mix(black + B(white − black), white, fillAlpha)`, followed by 0.97 holding tone and the global light, reproduces the measured 196/255 and 237/255 flat controls. At 128-point waves the endpoints are 0.36612901 and 0.96612900 and fill alpha is 0.49193549, giving local gain 0.29569 before blur. A single fixed contrast and lift can fit the flat controls but cannot also match that local gain. The endpoints follow `black = t − 0.15`, `white = min(t + 0.45, 1.03)`, `fillAlpha = 0.75 − 0.5t`, where t is quantized in 1/31 increments. The adaptive pane section below records the validated discrete tone fit and the source averaging domain.


## Content vibrancy

The light-mode native lossless captures isolate the backdrop B beneath opaque glyphs. The inferred unselected rule is `max(B − 0.9 luminance(B), 0)`, with luminance weights `(0.2126, 0.7152, 0.0722)`. Across 2,930 sampled opaque icon pixels, its RGB RMS error is 0.248/255 and maximum error 0.504/255. The selected rule is `clamp(0.5 B + C − 0.5, 0, 1)`. For the exported native tint C = `(0, 136, 255)/255`, 1,742 opaque selected pixels have RMS error 0.260/255 and maximum error 0.500/255. These fits concern those sampled light-mode pixels; they do not prove complete component parity.

Cranpose applies those transfers through the real glyph alpha mask. The selection's mask shares the bounded lens deformation and projects the glyph alpha independently, leaving the sampled background unscaled. The pane and raised lens render before the ink, so glass lighting cannot wash opaque selected ink. The vibrancy backdrop stays outside the bar transform; only its content mask is transformed. Transforming the whole backdrop loses the source during a hold. A composed GPU test at 3× scale checks all four visible icons and opaque selected pixels with zero red. It failed when ink passed through lens lighting and passes with the final layer order.

The dark native matrices use `clamp(B − 0.95 luminance(B) + 0.95, 0, 1)` for unselected ink and `clamp(0.5 B + C, 0, 1)` for selected ink. The native reference's blue tint resolves to `(0, 145, 255)/255` in dark appearance; over a 53/255 selection its opaque icon is `(27, 172, 255)`. The reference fixture supplies that resolved tint while the component preserves its caller's accent. `native_ink_matrices.csv` and its JSON provenance retain the native matrix rows independently of the shader implementation.

Both ink polarities now use the same backdrop and glyph-mask composition. The shared mean of the processed pane chooses light ink below luminance 0.6 and dark ink above it; the measured dark and light pane responses lie on opposite sides of this threshold. A regression reverses the supplied foreground preference over black and white glass and fails if the shared mean is ignored. Packed input and projected samples are held to their source-region texel centers so adjacent atlas slots cannot move the selection or leak into glyphs.

## Capture clock and acceptance

Native traces retain both UIKit event time and application delivery time. Cranpose's platform currently exposes delivery time in this fixture. Comparisons therefore align both recordings to delivery time and preserve the native event clock separately. Measured native delivery lag in the clock audit ranged from about 1 to 20 ms. This comparison does not measure hardware input latency.

The extractor retains all decoded frames, original presentation timestamps and source ordinals. It sorts nonmonotonic presentation times without renumbering source images. A changing clock barcode aligns movie and touch times; each report includes its 95th-percentile residual. The comparison rejects mismatched input clocks or unpaired gestures.

Pixel parity remains an unmet criterion until lossless, equally timed images match. Compressed motion frames establish where differences occur, not lossless equality. Public layer inspection identifies `vibrantColorMatrix` around both native content copies. Paired lossless screenshots with content visible and hidden isolate the color transfer; flat alpha blending does not reproduce it.

Remaining checks include content vibrancy, independently rendered lens content, the complete lens ray field, rim lighting, and physical-device behavior. Simulator recordings do not establish physical-display FPS or haptic parity.

## Candidate 29 interaction check

The simulator binary is SHA-256 `2179c841e5dcb7632607e15366c188c388b8041c517cfced662ac8745818640c`. The immutable build verified all 2,129 source files and the resolved iOS dependency graph; `just clippy-ios` and the release build passed. Both applications passed the four-route interaction test and the four surface captures. The Swift inspector was rebuilt with 2,877 paired steps and passed stepping, route selection, and playback. Clock residuals at the 95th percentile were 5.3 ms native and 7.7 ms Cranpose.

The retained report is `target/liquid-candidate29-comparison/index.html`. Its frames still fail pixel parity: the broad pane retains a different checkerboard blur pattern, the first contact responds late, the moving lens trails the native frame, and dark surfaces differ substantially. The resting whole-bar mean absolute RGB errors are 4.07/255 on light solid, 15.04/255 on light checkerboard, 15.70/255 on dark solid, and 33.94/255 on dark checkerboard. These are error statistics, not acceptance scores.

The composed contact regression reproduced a 100 ms lens width of 100.53 pt against the native 107.44 pt. Starting the contact springs at the delivered input timestamp gives 106.66 pt without changing the spring coefficients. Tests now inspect the rendered geometry at 50, 100, and 150 ms; isolated spring tests alone did not catch the delayed start in the actual component. The candidate 30 simulator recapture passed all four routes and retains 2,879 paired steps in `target/liquid-candidate30-comparison/index.html`. Geometry responds earlier, but the native rim remains stronger in the early contact frames and the sliding lens still trails. The clock correction alone does not establish optical or motion parity.

## Composed drag clock

A replay through the actual component exposed retrospective target application between input and display samples. Advancing the previous animation to the input timestamp before retargeting preserves its correct velocity. Across 226 native frame samples, composed position RMS fell from 4.33 pt to 1.19 pt and maximum error from 19.02 pt to 4.04 pt. `Animatable::animate_to_at` supplies this boundary consistently for pointer following, release, contact growth, and tap flight. Its unit tests compare explicit input-boundary sampling across springs, delayed springs, and tweens, and reject clock rewind. These motion tolerances remain larger than pixel parity.

## Touch lighting and layered inner shadow

The native global light applies saturation 1.2 and RGB offset 0.05 at held opacity 0.8448276. The local light uses saturation 2.7272727 and luma gain 1.8181818 at opacity 0.28448275. Its mask is a disk convolved with a Gaussian, both radius 46.5 pt; an isolated native mask peaks at 100/255. The analytic disk profile matches the sampled native mask within 2/255. Both lights belong in the pane image consumed by the raised lens. Disabling each native light changes the colored rim outside the pane, establishing this dependency.

Light onset uses a critically damped spring with stiffness 4000, fitted to all four native routes. Release uses stiffness 160. The local light stays at full strength until the first destination preview change, then moves to half strength and retains that factor through release.

The raised lens has a separate inset shadow with opacity 0.12, Gaussian radius 3 pt and vertical offset 7 pt. It shades the achromatic image; the chromatic foreground covers that shadow without sampling it. Multiplying the complete spectral result by a darkening factor would incorrectly darken the outer colored line. Setting the native layer's actual shadow opacity to zero raises the clear upper rim from about 79 to 82/255 and removes the small upper-face gradient. Merely hiding its parent layer did not disable the effect.

The retained native pane-input fixtures remove the raised UIView while preserving the pane geometry and touch lights. They are cropped without rescaling to 1206×339 pixels, starting at screen row 2283. Their source and fixture hashes and native build provenance are retained beside the PNGs. Rendering Cranpose's actual composed lens over these inputs passes the native clear-rim quadrature amplitudes within 1/255 and 102 shadow-region RGB samples within 2/255. The fully composed optical suite also passes these amplitude checks using Cranpose's own pane.

On the held flat-gray control, mean absolute RGB error in the lens rectangle (820, 70)–(1180, 295), relative to the cropped frame, fell from 3.05/255 to 1.52/255. With native pane pixels supplied as diagnostic input, it is 1.05/255. These are distinct comparisons; neither establishes pixel equality. The remaining concentrated edge errors require contour and sampling alignment work. The adaptive color transfer is covered by the isolated probes below. Spatial blur and contour sampling still differ on patterned backgrounds.

## Contact profile coherence

The native filter and shape share a single progress value: removing the enclosing bar transform gives lens width `95 + 16q` and height `54 + 16q`. Cranpose previously eased only the shape, which made the optical field disagree with the visible growth. Shape, refraction, spectrum and content projection now consume the same progress. A composed-frame regression exposed shape progress 0.00354 with refraction progress 0.03476 and requires them to agree within 0.001.

The copied native distance-field effects in `target/liquid-native-contact-effects-4` establish that the outer warp retains height 36 pt during contact. Only its amplitude changes to `9q`; the inner background return has independent height `7q` and amplitude `−17.5q`. The outer height was previously multiplied by q, suppressing the clear rim during growth. `GlassDynamics::edge_return_depth_dp` separates these two depths; its validated uniform participates in the glass-layer cache identity. The native edge-light curvature also interpolates as `0.7 + 0.1q`.

## Adaptive pane tone

Forty-eight native grayscale captures cover both foreground polarities, including controls around the dark/light transitions. The exported filter coefficients and capture hashes are retained in `native_pane_tone.csv` and `native_pane_tone_provenance.json`. They describe a global affine color transfer, rather than the previous fixed contrast/lift or a local blur-dependent frost adjustment. Cranpose's GPU coefficient probe matches these controls within 0.00003. Removing the discrete brightness steps makes that regression fail.

The empirical brightness index is `min(floor(32 * half(brightness) + 0.25), 31) / 31`, where `half` rounds to a 16-bit float. It predicts the held-out fine boundary captures, including the dark treatment at source 0.86 and light treatment at 0.87. This agreement does not prove Apple's internal implementation. The transfer endpoints are `max(0.1, t - 0.15)` and `min(t + 0.45, ceiling)`. The ceiling is 0.9 for dark treatment and 1.03 for light; a black or white fill supplies the final gain and offset. The test fixture retains those measured parameters independently of the fitted shader formula.

`Glass::adaptive_tone` obtains its source brightness from a shared componentwise mean over the layer's bounds. `SubstrateSpec::Mean` reduces source rows and then columns once per captured backdrop, rather than scanning the source in every output fragment. Filter padding is excluded: averaging it included the exterior shadow and lowered a 0.5 background to approximately 0.48. A GPU regression with black padding around a 128/255 region returned 97/255 before restricting the domain. Odd source sizes and a transformed child with preceding blur have numeric GPU regressions. The transformed-child regression exposed a missing substrate path during a press; transformed backdrop children now use the existing stage executor when they declare substrates. The two flat composed pane controls retain their native 196/255 and 237/255 response within 1/255. Patterned backgrounds and the complete interaction remain separate visual acceptance checks.

The native RGB quadrature captures distinguish brightness gain from color gain. With source luminance L, endpoints black/white, and fill alpha f, the face is `(RGB − L) × (1 − f) + L × (white − black) × (1 − f) + black × (1 − f) + fillColor × f`. Applying the grayscale gain to every color channel suppresses the native cross-channel response and desaturates the checkerboard. The renewed 24-image capture in `target/liquid-native-channel-probes-2` retains native binary and Swift source hashes; 36 sampled RGB triples are recorded independently in `native_pane_color.csv` with their capture provenance.

The pane's key/fill color matrix switches with the same tone polarity. Light treatment uses saturation 1.5, luminance gain 0.1 and offset 0.9; dark treatment uses saturation 3, luminance gain 1.35 and offset 0.15. The 48 tone fixtures also retain all three native matrix rows. A GPU probe of three colors per matrix rejected the fixed bright response (227/255 instead of 67.26/255 on one dark control). The adaptive response retains the requested highlight geometry while replacing its color transform.

On the resting dark solid control, the native selected face is 53/255 over a 19/255 pane. The previous white tint produced 30/255. A composed regression checks two selected pixels and one pane pixel, and the selected tint now uses the measured white contribution `(53 − 19) / (255 − 19)`.

A six-image background-kernel sweep in `target/liquid-native-background-opacity-1` changes only native `inputFaceOpacity` to 0, 0.5 and 1 over horizontal and vertical waves. The copied filter archives confirm each value. Within the lens rectangle, the extreme images differ by at most 1/255. This experiment rejects fading the displacement image by that field as an explanation for the remaining early-contact rim difference.

## Contact presentation timing

The contact fixture now uses `CADisplayLink.timestamp` relative to application delivery, matching the visible movie frame. Using the next display target postponed the sampled geometry. The four-route traces provide 304 contact and release samples; their files and native binary hashes are retained in `native_tab_contact.json`. Progress is recovered from the sum of unscaled width and height, which cancels the equal and opposite deformation.

The contact spring now directly drives progress with damping 1 and stiffness 600. The extra smoothstep has been removed. Across the recorded onset samples, equivalent size RMS falls from 1.285 pt to 0.143 pt. Release uses damping 1, stiffness 650 and an 8 ms delay, with equivalent size RMS 0.308 pt. Every route must independently pass a progress RMS of 0.025. The composed GPU regression checks the observed 50, 100 and 150 ms geometry and failed at 50 ms before this change (width 97.76 pt against 101.82 pt). Timing and deformation residuals still exceed pixel equality.

The composed release regression commits Account through real mutable selection state. It exposed a second retarget at the first frame after release: the constraint scope briefly retained the previous selected index and interpreted the difference as a new lift. The lens moved from release target 0 to target 1 and back to 0 at the same frame time, restarting its delay. Contact activity now changes only on touch down/up/cancel, preserving the release clock through selection recomposition. At 100 ms the composed progress fell from 0.369 to 0.320, against native 0.273. The general contact fit and the remaining capture-clock error remain explicit.

## Caption tracking

The native content export includes Core Text glyph IDs, positions and advances for all eight caption layers in `reference-content/caption-metrics.json`, with source and binary provenance. Matching the variation axes and GPOS kerning leaves a systematic spacing difference: at 10 pt the font's default horizontal `trak` entry contributes 24 font units, or 0.1171875 pt per glyph at 2048 units/em. For the medium Account run, Core Text reports 40.69394 pt; Cranpose measured 39.87793 pt without tracking. The native lossless caption test passed while Cranpose's Account ink was two physical pixels too narrow.

Registered fonts now parse the normal horizontal track once, interpolate its size entries in font units, and apply it whenever letter spacing is unspecified. Explicit spacing overrides it. Measurement, cached prefix widths, annotated runs and rasterization share this resolution. Fonts without a tracking table keep zero automatic spacing. The raw `ab_glyph` raster API retains its explicit pixel-scale contract. The table format and units follow Apple's [tracking table specification](https://developer.apple.com/fonts/TrueType-Reference-Manual/RM06/Chap6trak.html); endpoint clamping matches [HarfBuzz's table evaluation](https://github.com/harfbuzz/harfbuzz/blob/main/src/hb-aat-layout-trak-table.hh).

A synthetic table tests interpolation, signed spacing, invalid input, 1×/3× raster output, explicit overrides, cursor measurement and both cold/warm prefix caches without distributing the system font. Removing automatic tracking makes both rendering and measurement regressions fail. The common renderer suite passes 289 tests. Native outline rasterization remains a separate source of small pixel differences.

## Refraction of foreground content

The physical iOS 27 comparison at 20% tint, native source frame 1113 (0.972 s) and Cranpose source frame 707 (0.979 s), exposes chromatic foreground transport: the gray-checkerboard fixture's green bookmark splits into multiple colors where its top approaches the moving rim. Applying the spectrum before the foreground mask cannot produce this effect. The tab bar now inserts its independently refracted and anchored foreground between the inner image warp and the existing chromatic pass. Face tint and tone are evaluated below that foreground. No refraction, spectral-kernel, geometry, or motion coefficients changed.

The foreground regression compares RGB absorption centroids over a neutral backing for three template symbols and three accents. It passes all nine combinations with content under the spectral pass. Deliberately putting that pass before content collapses the first fixture's channel spread to 0.002105 physical pixels and fails the greater-than-one-pixel assertion. A separate settled-color regression checks the measured foreground matrix against the settled backing image, so moving the face tint above the glyphs fails. These tests establish layer ordering and channel transport; they do not establish exact native pixel equality.

Splitting the material exposed a generic renderer shortcut that drew the terminal shader with empty auxiliary inputs. When the inner warp became terminal, its settled blur read one texel across the lens. Direct terminal composition now requires a shader without substrates; shaders declaring mean, average or blur inputs use the complete effect path. The terminal-chain regression fails without this guard (255 versus 125 for the mean input), and all eight substrate tests pass with it. The same eligibility check covers child surfaces.

The native content portal has a displacement filter independent of background refraction. Its held amplitude is −17.5 pt and its SDF depth is 14 pt, both scaled by contact progress. The `native-contact-filters-100.json` archive independently reports amplitude −9.50945 and depth 7.60756, the same progress ratio. Uniform magnification alone leaves glyphs undistorted as the moving edge crosses them.

The glyph mask now samples this inward field before its 1.16× projection. Foreground and background use one shared smooth capsule distance function and circular displacement profile. The background keeps its separate 7 pt inner depth. Thirty-two native signed-map samples, with capture and source provenance in `native_content_displacement.json`, cover both straight edges and both caps. The GPU field regression failed at 128/255 against native 81/255 before adding this path. A second regression follows a known alpha ramp through the actual glyph-mask fragment; removing the warp produces 64/255 instead of the native-coordinate expectation 88.28/255. Both tests pass with the warp enabled. Full foreground chromatic recomposition and raster-edge differences remain separate from these coordinate checks.


## Optical projection during a drag

A live native sample at 0.988 s in `target/liquid-native-drag-shape-1/native-contact-filters-980.json` keeps the complete lens hierarchy at 111 × 70 pt. Its ancestor scales it to 120.15179 × 67.85191 pt on screen. Every backdrop, displacement SDF, content portal and highlight receives that same transform. Rebuilding a capsule at its new width and height instead changes the cap curvature, the refraction depth and the position of glyphs relative to the rim.

The tab now keeps its base capsule and projects the complete optical field. Source coordinates are mapped back to the unchanged screen backdrop; the content displacement shares that projection. The native glyph portal has `matchesPosition`, `matchesTransform` and `matchesOpacity` enabled; its source coordinates retain their independent 1.16× magnification without squashing the glyphs with the lens. Motion no longer adds an unmeasured angular wobble to the native outline. The rim scissor optimization is disabled for a nonidentity optical projection because its bands assume the original outline. Identity projection restores that optimization.

The native content-kernel experiment in `target/liquid-native-content-kernel-1` replaces only the content portal's image with four cosine phases on each axis. It retains the live native SDF and displacement filter. The measured source shifts, stored with binary/source provenance in `native_content_kernel.csv/json`, independently confirm the inward mapping. The glyph-mask regression checks 128 axis/projection samples against those measurements. These coordinate and geometry tests do not establish total pixel parity.


## Current simulator comparison

The retained iOS build is SHA-256 `f979d8ed53b029d3bceecc46e328f1dd7ce1bbc1187bfa9a8db300ba181e40ad`, built from 2,167 verified source files at main `12c0fe9c806cc30955a5d9fcd18abdf844c79b79`. Its installed binary matches the immutable build. The iOS clippy and release recipes passed. The final vibrancy GPU suite passed 25 tests; the unchanged optical projection, surface and specialization checks passed with the same production sources. All eight Cranpose iOS UI tests passed. The Swift inspector passed stepping, route switching and playback with 2,869 paired steps in `target/liquid-candidate44-comparison`.

The held flat-gray lens rectangle remains at mean absolute RGB error 1.52450/255, 95th-percentile channel error 5/255 and maximum channel error 107/255. The concentrated rim error means this is not pixel equality. The unscaled lossless native and Cranpose crops are retained in `target/liquid-candidate44-optics/held-optics.png`; `join.png` enlarges the same join equally for inspection. The resting surface errors are 1.924/255 light solid, 4.663/255 light checkerboard, 1.971/255 dark solid and 4.499/255 dark checkerboard.

Every paired motion frame was included in the image-error audit. Visual review covered contact, slide, stop, held idle and release on all four routes, plus the largest-error frames. Lens projection no longer squashes the glyphs. Remaining visible differences include the reflected caption at the moving rim, patterned-background blur, early rim strength, and the lens's motion relative to the delivered input clock. Native places its chromatic backdrop after its content displacement layer; Cranpose currently composites its glyph mask after the complete glass. That ordering difference is a supported next investigation, not a verified explanation for every caption difference.

The native and Cranpose movie-clock 95th-percentile residuals are 5.33 and 6.67 ms. At 1,000 pt/s this uncertainty and the retained input-delivery difference are material. Native touch events separately record hardware time; Cranpose's platform input currently exposes delivery time. The comparison preserves both sources without shifting frames to minimize picture error. The motion captures are compressed and do not establish lossless pixel equality or physical-device latency. Pixel parity, physical-display FPS and haptic parity remain unmet acceptance criteria.

A quartic capsule-join experiment reduced the isolated native SDF fit error but increased composed held-lens image error from 1.52450 to 1.74161/255, with maximum channel error increasing from 107 to 149. It was rejected and its images retained under `target/liquid-curve-quartic-experiment`; production retains the quadratic join profile.

### Complete contact and rebound audit

`target/liquid-motion-audit-45` retains the installed Cranpose 44 and native 29 recordings. Pairing now uses both full recorded intervals; the previous intersection removed nine source updates at the boundaries. The 2,878 paired updates include every source frame, with missing coverage explicitly labeled. Four 0.1× videos preserve 787, 621, 645 and 825 updates, verified against their encoded frame counts. Original PNGs remain the pixel evidence; H.264 videos are viewing previews. The Swift inspector adds explicit before/after down/up controls and the final frame. Its UI test and the 23 comparison-tool tests pass.

The geometry regression now replays 824 native presentation samples through the composed widget and captures each GPU frame: 45 contact frames, 91 or 137 held-drag frames, and 47 release frames per route. Touch up is dispatched at its recorded timestamp. The first and last geometry samples are retained; frames before the native raised layer exists remain in the pixel recordings without invented layer bounds. The existing drag bounds helper omitted the optical projection, so it did not measure the deformed silhouette. The corrected helper applies both projection axes.

The regression fails on the unchanged rendering model. The reverse fast route has 7.3985 pt maximum dimension error; its drag-phase dimension RMS is 3.1054 pt. During the forward fast rebound, native width reaches 92.8326 pt at 1.41259 s while Cranpose remains 101.1342 pt wide. The visible native negative deformation also breaks equal-and-opposite width/height exchange: its width/height are 87.9429/84.8679 pt during the reverse fast squeeze. A single exchange variable cannot produce that pair from 111/70 pt.

Contact itself deforms the bubble. After removing the enclosing bar scale, left-side contact first produces about −0.75 pt exchange and right-side contact about +0.75 pt; release has the opposite sign at the final destination. This supports investigating the bar's lift and collapse as inputs to deformation. The diagnostic in `target/liquid-shape-regression-45-world-motion` sampled the transformed center and allowed deformation to continue after contact progress reached zero. It reduced contact exchange RMS from about 0.376 pt to 0.190–0.234 pt, but worsened fast-route release exchange RMS from 0.586/0.572 pt to 0.852/0.715 pt. The diagnostic was reverted; its patch and every rendered frame are preserved. Changing only those inputs does not explain the native dynamics.

The exploratory linear and coupled-spring fits are retained under `target/liquid-shape-regression-45-before`; none was adopted. The live native rebound animation archive contains matching-layer animations but exposes no spring constants for the lens transform. Motion parity and pixel parity remain unmet. The new full-sequence regression remains red, and no rendering change or new Cranpose binary is claimed for this audit.

### Continuous left → right → left capture and iOS 27 preflight

The reference branch was rebased onto main `0ee51e6920eae1003b5d57b6bbdce25997a42411`. Build 46 uses 2,174 verified source files; both simulator and physical iOS builds preserve the same source inventory and have matching local/remote dependency graphs for their respective targets. The simulator binary is `eab8d318adc498737d9ca07af082dc77bd667dfe50dd3ecd885f9394a9f094a4`. `target/liquid-candidate46-app` and `target/liquid-candidate46-device-app` retain hashes, build records and installation evidence. The native and Cranpose reference apps are installed on the physical phone. Build 46 changes initial selection for the gesture fixture; it does not change the material or motion model.

`target/liquid-reversal-comparison-46` contains one continuous finger-down path: right-side contact, left at 1,000 pt/s, right at 250 pt/s, left at 1,000 pt/s, held idle, release and 0.8 s of settling coverage. Native and Cranpose each delivered 96 touch samples with direction sequence −1, +1, −1. The previous parser collapsed these samples into a single leg; the failing reversal regression proves that loss. The corrected parser preserves every sample and validates the actual trajectory against the archived plan. Separate failing tests cover pairing different environments and different planned trajectories.

The comparison retains all 379 native and 534 Cranpose source frames as 913 paired updates. Its 0.1× video has exactly 913 encoded frames; finger indicators show the latest delivered sample, without interpolating input or modifying the captured pixels. Missing coverage at either recording boundary is explicit. XCTest records this environment as iOS 26.5 Simulator build 23F77, viewport 402 × 874 pt. Native/Cranpose clock residuals at the 95th percentile are 4.33/14.67 ms. FFmpeg emitted a duplicate-DTS warning while reading the native clock strip; source timestamps and frame counts were retained. Native/Cranpose reversal UI tests and the invalid-path helper test pass. The 29 Python tool tests and precommit gates pass. The new capture visibly retains the existing rim, reflected-caption and shape differences; neither motion nor pixel parity is established.

The initial physical preflight failed before executing a test with “Timed out while enabling automation mode”; its result bundle remains at `target/liquid46-phone-settings-source/target/liquid46-phone-settings.xcresult`. Subsequent USB captures and the system-slider verification pass as documented in the physical comparison above. Xcode 26.6 build 17F113 uses SDK 26.5 to run the reference against the phone's iOS 27.0 build 24A435; the running OS supplies the native component.

## Fixed content coordinates and exact pixel auditing

The iOS 27 enlarged content cells and their base cells share centers throughout the continuous drag. Contact scales each cell from 1 to 1.16 around its own center. Both cell copies follow the enclosing bar; the moving lens only supplies selection and edge refraction. Cranpose now carries that fixed cell grid separately from the lens silhouette. Magnifying the combined content plane around the moving lens produced 4.932953 points of Browse icon drift in the robot regression. The original shader also failed an exact comparison of central mask pixels as the lens moved left, right and left again. The corrected projection preserves all 800 checked RGBA pixels exactly. The interaction robot measures offsets `[0.6227875, 0.6227875, 0.6227875]` at the three held lens positions, so measured icon drift is zero. The physical device build passes the continuous left–right–left test at 25% tint. In the stationary left-cap crop `[42, 110, 170, 300]`, mean absolute RGB error decreases from 12.89664 to 9.89714/255; source frame times differ by about 8 ms and the recordings are compressed. The full composed suite has nine failures on both the saved pre-edit snapshot and this build; the moving-content regression is the additional failure removed by this change.

`pixel-audit.py` retains every paired timeline step and compares original decoded RGBA pixels without registration, resizing, smoothing or a channel tolerance. One changed channel by one value fails equality. Its viewer includes raw channel readings, absolute differences, source frame numbers and timestamps, missing coverage, distinct source frame counts and longest source intervals. Repeated recording frames do not count as additional temporal samples. XCTest video in these runs is approximately 30 frames per second; presentation-layer traces resolve more motion samples, but neither repeated video frames nor asynchronous image pairs prove equality at every display refresh.


### Settled backdrop blur and independent content cases

Native iOS 27.0 (24A435), on the physical iPhone 17 Pro Max at 3×, has a separate Gaussian backdrop layer at `UITabBar/0/0/1/0/1`. Its opacity is zero during a stationary held contact and one after release; its filter radius is 2. The blur follows the outer displacement and precedes the inner displacement. Cranpose now resolves this stage's blurred substrate and crossfades it with the clear outer warp using release activity. The ink mask remains separate. The generic renderer also supplies declared substrates to shaders inside effect chains; previously those shaders received empty substrate regions.

The settled-blur robot rejects the missing layer: its normalized second/first difference ratio was 1.6736035 against the 1.25 ceiling. The first working chain implementation reduced it to 0.40058056. A GPU regression independently compares nested mean, block-average and blurred substrates against standalone shaders. A second GPU regression checks a fixed blur kernel at four opacities and preserves separately rendered foreground pixels exactly.

`NativeRestingBlurTests/testKernel` applies the captured native Gaussian filter to a step image in four quarter-pixel phases, restarting the reference app for each isolated experiment. Lossless screenshots measure standard deviations of 6.0212, 6.0052, 5.9894 and 5.9417 pixels. This establishes the native radius-to-standard-deviation conversion; it does not establish the complete backdrop capture pipeline. Cranpose's Gaussian uses standard deviation equal to half its radius, so the tab material uses radius 4 points. Kernel truncation and substrate sampling still differ. `target/liquid68-kernel-evidence` preserves the lossless images, sampled CSV and image hashes.

The content matrix changes labels, reorders the four template symbols, changes the shared icon/text accent, and uses saturated and grayscale checkerboard palettes. Native accessibility cell bounds change with content: the grayscale case's outer tab centers are 78.75 and 361.25 points, versus 77.25 and 362.75 for the original fixture. The initial comparison correctly rejected the resulting unequal test paths. `REFERENCE_POINTER_PATHS` replays each native path verbatim in Cranpose, preserving this layout difference in the pixels. No registration or fixture-dependent material parameters are introduced.

The exact RGBA audit now uses integer Pillow histograms. Its results match the scalar implementation, including alpha-only changes. On the recorded 475,200-pixel comparison, the calculation took 0.002967 seconds versus 0.2325 seconds for the scalar version. The deliberately broken unequal-pixel counter fails the test; this is a tool calculation measurement, not device rendering performance. The existing nine composed shape, lighting, tone and spectrum regressions remain unmet.

## Motion stability and control comparison, 2026-10-01

The simulator reference is iPhone 17 Pro, iOS 27.0 (24A434), 402×874 points at 3×. Work is isolated on `codex/liquid-motion-parity`, based on `15ee8a901`. The motion fixture reuses the continuous native left → right → left route, touch-delivery clock and unmodified frame comparison above. The latest comparison retains 1,153 paired steps; native and Cranpose clock residuals at the 95th percentile are 9.0 and 12.7 ms. Capture success does not establish lossless equality or physical-display FPS.

The content wobble came from changing the retained text raster's scale as a glass transform crossed a scale bucket, then abandoning that raster on a stationary frame. A scale change from 1.03519 to 1.03526 selected raster scale 1.0905 and moved the measured caption-to-icon distance from 38.64 to 39.43 points. The renderer now retains unchanged content across motion and pauses, with one eighth-octave of growth headroom and a two-times oversampling bound. The 43-frame content-anchor robot reduces vertical drift from 2.099 to 0.0573 points; horizontal drift is 0.0496 points. A paused-frame regression drops 12 layer renders, 118,623 rasterized pixels, 11 new textures and 13 glyph misses to zero while preserving the captured bytes.

The control fixtures cover slider endpoints and dragging, toggle states, segmented selection, plain/prominent/icon buttons, chips, cards, plain/grouped menus, search, navigation headers and list rows. Both XCTest suites pass 13 tests covering 41 captured states. Their geometry checks use a half-point tolerance; their image comparison has no channel tolerance, registration or resizing. The changes correct control dimensions, label sizing and order, menu placement and trigger disappearance, search-field height, separators and duplicate navigation-title accessibility. Five motion robots pass, including the caption anchor, navbar work budget, segmented glide, slider geometry and dropdown dismissal.

Cards and buttons use separate light/dark face transfers fitted against five gray inputs. Native card center responses are `[136,171,203,232,254]` in light mode and `[32,81,116,129,122]` in dark mode; button responses are `[130,161,192,221,249]` and `[31,88,132,163,182]`. The composed GPU regression permits eight channel values around these native samples. This is a bounded tone check, not exact material parity. Card shadow fitting gives approximately 16.3-point Gaussian standard deviation, 8.3-point vertical offset and 0.116 opacity. The revised card profiles reduce full control-region RGB mean absolute error from 2.607 to 1.267 on the light solid fixture and 5.866 to 4.936 on the dark checkerboard fixture. Pattern transmission, the native rim and system-symbol outlines still differ visibly.

The correctness changes retain unchanged foreground independently of its live backdrop, batch flat backdrop effects in their parent scene, and pin all reusable atlas outputs under the existing 96 MB retention budget. They remove the admission sort/allocation that let an earlier changing pane starve a later stationary pane. Capture hashes restrict solid fills and rectangular clips to the pixels actually read. Rounded masks share the capture rectangle's near-integer conversion: an edge alternating between 1094 and 1093.9999 pixels previously invalidated two otherwise unchanged card backdrops. The eight-step scrolling-card regression stays within the existing four-blur page budget and compares each cached frame byte-for-byte with uncached rendering. The strict fractional-density scroll regression retains its original limits; observed drift is two to six pixels at one channel value.

On `macm3`, eight alternating ABAB/BABA runs measure GPU timestamp busy span while scrolling the Liquid page for 360 frames at 393×816 points and density 2.75. The five warmed 60-frame windows in each run give main `15ee8a901` a mean of 2.738 ms/frame (run means 2.708–2.764), versus 2.5875 ms/frame (2.564–2.600) for the final candidate: 5.5% lower. `liquid-motion-gpu-15ee-maskfix15` retains all runs, thermal/process snapshots and immutable executable hashes. This shared macOS host does not provide the repository's exclusive GPU lock. The result is GPU work timing, not physical-display FPS or evidence of a universal speedup.

The affected-crate rerun passes 1,226 tests, workspace doctests pass, and the core release suite passes 964 tests. This follows the full workspace run's 6,746 passes and three failures: two stale button-tint expectations and the scrolling-card blur budget, all covered by the successful rerun. The explicit native optical audit runs all nine existing targets and all nine still fail; the normal suite does not count those ignored targets as passes.

Evidence is retained in the `liquid-motion-*` result bundles, source traces, lossless control probes, comparison reports and build/benchmark logs. `liquid-motion-controls-lights14-comparison` contains all 41 control cases; `liquid-motion-navbar-lights14-comparison` and its pixel audit retain the continuous route. The native filter archives also expose a separate SDF key/fill lighting effect; matching that layer and the remaining optical parity targets requires further work. These captures must not be presented as exact iOS pixel parity.

The isolated control-highlight probes in `liquid-motion-control-highlight20` distinguish that SDF effect from the backdrop filter. Twelve captures cover raw and filtered lighting over black, plus each original control with only its highlight disabled. The card/button effect has one-point key/fill height, curvature 0.75, diffuse height scale 8, diffuse amount scale 0.15 and diffuse spread scale 0.65. The key/fill angular spreads are approximately 1.51262 radians for cards and 1.39626 for buttons. On the dark card's top center, the first three interior pixels are 90, 73 and 59 with the highlight, versus 32, 32 and 32 when disabled. Its center tone is unchanged. The filtered output differs from a constant white border, so a border approximation is not part of this change. The probes validate the native layer/effect class, reject stale archives, and preserve source, executable and image hashes.

## Control structure and transmitted light, 2026-10-01

The `structure29` evidence separates the gray track, outer backdrop displacement, inward surface displacement, label portal, spectral foreground and contour lighting. A smaller gray region under the lens is transported background content; compressing a rectangle in Y cannot reproduce its curved boundary or the label distortion. The held segmented background uses an outward 9-point field with 36-point depth and an inward 6.6-point field with 4.4-point depth. The switch uses an 11.5-point inward field with 6.9-point depth. Their fields share the lens projection. The switch's neutral track is translucent system gray rather than an opaque theme approximation.

Native single-stage ablations remove the outer warp, surface warp, portal, content warp, ring shadow, spectrum and contour highlight independently. The gray track recovers its height when the outer warp is disabled. Disabling the ring shadow removes the dark inner band and lower contour shadow while leaving its bright opening. Its archived parameters are Gaussian sigma 3 points, Y offset 8 points, stroke width 4 points and opacity 0.1 for segmented selection (0.15 for the switch). This is distinct from the weak ordinary silhouette shadow.

The segmented foreground disperses the already-composited track and labels. The native archive gives a 2.315789-point spectral extent and −π/12 angle; treating that extent as a per-band step triples the spread. The candidate uses seven wavelength samples within that total extent and limits their footprint to the material edge. A separate earlier key/fill highlight supplies the thin continuous contour before dispersion: height 1 point, offset −2/3 point, amount 0.5, color bias −0.3, angle and spread π/2. Combined highlight/spectrum ablations distinguish that stage from the final key/fill pass. The lighting response and spectral footprint remain approximations, not recovered native kernel equations.

The outer and inward source maps are composed before sampling to avoid another intermediate surface. Segmented labels retain their own two inward maps before the foreground spectrum. The fused sampling differs from native intermediate rasterization: native joins ink at the curved edge more densely, while the candidate retains separated letter fragments. The lens robot verifies transmitted track contrast, displaced ink, chromatic separation, a visible contour and the bright opening in the shadow. Those feature checks do not establish pixel equality.

The changed capture layout exposed fractional composite partitioning in the renderer. Separate scissors expanded adjacent shadow fragments onto the same pixel, and the fragments also changed backdrop cache keys for identical content. Deferred composites now retain their whole coverage and block later overlapping draws in painter order. Their cache description merges drawn and pending composites by Z. This removes fragment copies and the temporary blocker clone/coverage allocation. The eight-step scrolling regression again preserves cached/uncached RGBA bytes within 17 passes and six copies; 340 renderer contract tests and 60 composition tests pass.

Layered controls fold their inactive material features while keeping projection, partial activity, rim strength and shadows dynamic. The supplied control profiles retain the same program through contact and dragging. Other materials keep the shared program, with zero-weight interior work skipped. Key/fill shading skips its unused background sample and color calculation outside the lit band. The content shader reuses its first distance field and central spectral sample and returns the original source where both displacement fields are identity. The three held/rest control captures remain byte-identical after these optimizations; 340 renderer contract tests, 324 graphics tests and the strict scrolling inventory pass.

The final Mac15,7 ABAB/BABA GPU comparison uses the same harness in both binaries: 960 moving warmup frames followed by 480 measured frames. Every 60-frame leg in both variants proves 59 changed pictures. Active-control GPU span averages 0.2003125 ms before this batch and 0.1815625 ms afterward; run ranges are 0.200–0.20125 and 0.16125–0.18875 ms. The 360-frame scrolling sequence, excluding its first 60 frames, measures 2.857 versus 2.881 ms; ranges are 2.828–2.886 and 2.862–2.912 ms. Thus active control work decreases, while scrolling has a small positive difference with overlapping ranges. The unchanged pass/copy limits still hold; a universal non-regression claim is not established.

The shared Mac has no exclusive GPU lock; the repository wrapper reports that limitation. Every final run retains thermal-status and process snapshots. Per-stage occupancy intervals overlap and must not be summed as frame time. Earlier local trials overlap other work, and a separate shader-program experiment did not recover enough cost; all are preserved alongside the accepted measurements. These are GPU diagnostics, not physical-display FPS. The full workspace run passes 6,748 tests and 964 core release tests; simulator capture success remains separate from native pixel parity.

The later query-lifetime audit invalidates the structure29 timing values above for performance acceptance. The retained images and pass/copy counts remain separate evidence.

Evidence lives outside the worktree at `/Users/s/develop/artifacts/cranpose-liquid-motion-parity-2026-10-01/structure29`. It preserves the causal reference captures, original recordings, traces, rejected diagnostics and build/test logs. The ten strict native parity audits remain failing without changed assertions. Reverse seekbar release still lacks native touch timestamps, bottom-bar deformation remains outside its recorded limits, and exact optical and physical-display performance parity are not established.

## Floating chips and buttons on two checker backgrounds

The `floating30` reference contains action chips, unselected and selected filter chips, ordinary and prominent text buttons, and circular icon buttons. Each has a continuous press/hold/release and drag-out/release recording over both black/white and rainbow 8-point checkerboards, at the same origin and 402 × 874-point viewport. The review retains every recorded frame at its original timestamp. Native layer archives, isolated-layer experiments, build inventories and rejected candidates accompany the images under `/Users/s/develop/artifacts/cranpose-liquid-motion-parity-2026-10-01/floating30`.

The dark-rainbow extension retains the light control theme, overlays the rainbow cells with 65% black, and uses a further 55% black overlay on alternating cells. This changes the environment without selecting the dark-theme material. Native and Cranpose each pass all 12 additional interaction cases. Their bare-background lossless screenshot patches differ by at most one channel value; the installed candidate binary hash is verified. The combined viewer contains 36 cases and 31,576 original frame steps. Native button, chip and filter-chip contact archives report identical filter settings on the bright and dark rainbow backgrounds. The observed appearance still changes through those backdrop-dependent filters. This capture tests static scene adaptation; it does not establish adaptation timing while the environment changes or dark-theme parity.

Floating controls keep a fixed input target while their visual surface expands by 16 points in width, scales uniformly and strains toward the drag. Contact light and deformation use independent animation channels. Native off-center contact and release-boundary experiments cover origin tracking and cancellation. Public interaction regressions cover release tolerance, secondary pointers, scroll interception, keyboard activation and replacement callbacks. Explicit minimum constraints reach the visual surface, including empty-content buttons.

The material keeps a sharp refracted image and a separate blurred fill. Its inward optical distances stay fixed as the outer silhouette expands. Native half-blur and zero-blur ablations distinguish that spatial mixture from a saturation error: the half-blur native rainbow capture reproduces the earlier candidate's broad colored patches. A 32-point Cranpose blur radius supplies the wider fill footprint; the renderer defines Gaussian sigma as half its radius. This is an observed mapping between the two blur controls, not a recovered native kernel equation. Black/white checkers alone concealed the error because their blurred average was already nearly uniform.

Seven flat native RGB inputs distinguish luminance transfer from chroma gain. Applying the black/white curve independently to saturated RGB channels crushed color. The common face-tone path now transfers luminance and preserves the separately scaled chroma before clamping. Native and candidate flat-color samples differ by at most four channel values. This correction also reaches cards and toggle materials; segmented glass uses the identity curve. Existing control robots and the full workspace suite cover the shared consumers.

Native ablations identify a global contact matrix, a blurred white contact disk and a separate directional reflection layer. The reflection samples the transmitted surface through its own color matrix: over blue it becomes cyan, while over black it becomes gray. A white outline cannot reproduce both. The implementation fuses body lighting with the material, reuses the contact function for foreground lighting, caches its shader and keeps animation reads in layer properties. The reflected rim's angular and inward envelopes remain approximations.

Selected chips retain separate material tint, white-label opacity, blue-label opacity and blue-label vibrancy. Four native transition recordings cover selection and deselection on both checkerboards. During one deselection sample the incoming blue layer has opacity 0.4628 and its vibrant color matrix has alpha 0.4232, while the outgoing white layer has opacity 0.5372. Combining those independent stages explains the muted incoming blue; changing the foreground color immediately does not. The native channels follow an approximately 470 ms default cubic timing curve with different onset times. Optional per-frame filter archives retain the evidence; they are disabled for ordinary captures and performance runs.

The chip interruption robot reverses during the initial delay and at 50, 150 and 350 ms, in both directions on both checkerboards. The original implementation changed 4,492 color channels at a zero-time reversal inside the control. Remembering the blue filter's state and retaining layer order while both labels remain visible removes that jump. These continuity checks permit one channel value of raster rounding; they do not establish native rapid-reversal timing parity. Selection semantics and the single accessible label update immediately.

Backdrop retention stores the sharp input and declared blurred substrates independently of the live shader uniforms. Replaying those inputs uses the current shader and keeps its output hash visible to glass above it. Mean substrates retain their layer-domain dependency, and changed source pixels, blur parameters, capture geometry, density and atlas placement invalidate reuse. The existing bounded texture cache owns the retained inputs. Exact composed regressions cover direct and isolated surfaces, changing source content and a second glass layer; uniform-only updates perform no repeated blur passes. All 377 renderer integration tests pass, with the ten existing native parity targets still ignored and unmet.

Content masks return before sampling material substrates. They now omit the inherited frost, mean and pane inputs instead of running unread blur passes. The composed regression fails before the correction and then produces byte-identical masks with and without material settings, with zero blur passes. Substrate selection stays in the shared shader specialization, so every content-mask consumer receives the correction. The separate shader guard regression also passes for the chip tint crossfade.

Performance acceptance remains open. The two eight-run ABAB/BABA comparisons in `performance22` and `performance26` are invalid for acceptance: the timestamp audit found backwards end timestamps for the final output-conversion pass in every sampled window. The report silently omitted those passes while counting their frames, so its span cannot establish either a regression or an improvement. Raw results, process and thermal snapshots, and immutable binary hashes remain available for diagnosing the measurement defect. The repeated-contact route does establish equal changing-picture coverage: both implementations change all 59 adjacent image pairs in each measured 60-frame leg after warmup. Correct GPU timing and physical-display measurements are still required.

The timestamp regression reproduces on the M5: 31 counted frames contained only 22 output-conversion intervals, with one incomplete span reaching an impossible 1.4 billion milliseconds. Moving resolution into the render command encoder does not fix it; raw pairs still combine current starts with older ends. The corrected asynchronous readback ring owns one query set per in-flight frame and resolves it only after GPU completion, releasing it after mapped readback. This avoids blocking the render thread. The public integration test requires complete output-pass coverage, no invalid or dropped frames, and sustained readback over 32 captures; it passes on M5 and M3. Invalid, failed and over-budget samples are exposed in the report, and partial frames contribute no timing totals. The complete renderer suite passes 312 unit and 381 integration tests, with the same ten native parity targets still ignored and unmet. These timing checks do not establish floating-control performance acceptance.

With corrected timing, `performance30` completes all eight ABAB/BABA legs under the exclusive M3 host lock. After 960 warmup frames, the 480-frame warm means are 0.70125 ms for the prior material and 0.873125 ms for the floating candidate: a 0.171875 ms (24.5%) GPU-span increase. Baseline run means span 0.6600–0.7200 ms and candidate means 0.8675–0.8800 ms. Every reported window has zero invalid or dropped samples, and every measured motion leg changes all 59 adjacent frame pairs. Both binaries use the corrected renderer and timestamp ring; immutable hashes, source inventories, raw logs, process snapshots and thermal readings accompany the results. These headless GPU diagnostics establish a regression; they are not physical-display FPS. The older material intentionally fails the unchanged native-transmission guard, so reverting its optics is not a correctness fix. Performance acceptance remains open.

Two later diagnostics are rejected and absent from the product. Folding foreground contact lighting into the content-mask sample removes an intermediate raster/filter boundary and changes channels by up to 222, even while retaining an offscreen source. A mask-only shader specialization changes only seven channels by one across 144 captures, but its exclusive eight-run GPU comparison is flat: 0.8640625 ms before and 0.866875 ms after. Both patches, binaries and logs remain in `floating30`. Static text input is already cached independently of light uniforms; another text cache would duplicate existing work. The foreground lighting stage and its isolated content input remain necessary to preserve sampling and compositing order; the grid-matched composite below removes the separate output target.

Native and candidate activation suites each pass all 36 checker cases. Those successes do not establish optical equality. The rainbow review shows a darker, more continuous candidate contour, particularly along the right and bottom edges. Native touch timestamps are still absent from Cranpose's iOS input, label rasterization differs, and the exact rim profile remains unresolved. Floating groups and dark-mode motion have not received this new paired capture matrix. The previous ten strict native parity failures, reverse-seekbar timing gap and bottom-bar deformation gap remain open; their assertions are unchanged.

## Shader pass cost with the accepted optics

`shader-perf35` removes an unnecessary effect target and blit when a child's content is already rasterized on the parent's pixel grid, including a matching uniform scale. The foreground shader still reads the same isolated content image; the refraction, dispersion, blurred fill and contact-light equations are unchanged. The moving floating-button fixture drops from six render passes to five, with one fewer offscreen acquisition and about 4 MB less retained GPU memory. This does not merge foreground lighting into the glyph-mask sample.

Arbitrary runtime shaders cannot take that path merely because their grids match: `@builtin(position)` belongs to the render target. The regression exposes 8,956 divergent channels, with a maximum error of 74, on the existing translated path. Runtime shaders now explicitly declare position-independent output before either child fast path can remove their pass. The declaration defaults to false, participates in effect equality and hashing, and is set by the audited UV-based built-in shaders. A composed regression compares local-position and UV-based shaders against separate effect passes across five scales and three display densities, including empty children. Backdrop shaders retain their existing parent-target position contract.

The exclusive M3 comparison uses external Metal System Trace with the app's timestamp queries disabled. The wgpu Metal timestamp implementation inserts barriers for its counter samples, so the earlier instrumented spans measure a different workload. The corrected query-ring test remains useful for lifetime correctness; instrumented spans are not production latency. The final twelve-leg order is accepted/optimized/old, accepted/optimized/old, old/optimized/accepted, old/optimized/accepted. This preserves ABAB/BABA ordering for each pair. Each leg retains 1,447 complete render command buffers: seven initial poses, 960 moving warmup frames and 480 measured frames. Every measured 60-frame leg changes all 59 adjacent pictures.

The accepted material's four warmed GPU render-buffer means are 0.267782, 0.240756, 0.264302 and 0.262762 ms. The optimized means are 0.224745, 0.220071, 0.234802 and 0.240703 ms. The overall mean falls from 0.258900 to 0.230080 ms, an 11.13% reduction, with all four paired comparisons improving. The older incorrect optics average 0.232272 ms; their range overlaps the optimized material's range, and the mixed pair directions do not establish a separate gain against that version. The old version still fails its unchanged native-transmission assertion after completing the motion frames. These measurements cover headless GPU render work, not physical-display FPS or end-to-end application latency.

The host lock spans the entire sequence. Preflight rejects live competing compilers or demo apps; cancellation can leave a compiler alive after its wrapper releases the lock, so the final runner waits at most 60 seconds under the exclusive lock before its first clean preflight. All twelve final process snapshots are clear, including the reference-app process name. Thermal-status records accompany every leg; `pmset` reports no recorded thermal/performance warning or CPU power status, not measured temperatures. Partial runs, rejected arithmetic changes, source inventories, immutable executable hashes, raw traces and aggregation scripts are preserved.

Lossless before/after comparisons cover 186 floating-control captures on black/white, rainbow and dark-rainbow checkers: 86 channel values change by one, with no larger differences. The three toggle/segmented rest and held captures are byte-identical. The native-parity assertions are unchanged. Four existing dark-rainbow contrast assertions fail identically in both binaries; the frames and failures are retained, not counted as passing optical tests. The new path preserves the accepted appearance within its existing one-channel raster-rounding bound, without establishing native pixel equality. The exact native rim, glyph rasterization, reverse seekbar timing and bottom-bar deformation gaps remain open.

The shader build passes all 36 fresh simulator interaction cases across the three backgrounds. The viewer retains 31,570 native/candidate frame updates at their original timestamps. After rebasing onto main `8ccdd9217`, all 6,767 workspace tests, 962 release-core tests, doctests and workspace clippy pass; 18 existing skipped tests, including the ten strict native parity targets, remain skipped. The iOS simulator release build also passes.

Evidence is retained outside the worktree at `/Users/s/develop/artifacts/cranpose-liquid-motion-parity-2026-10-01/shader-perf35`. The performance build uses the immutable accepted-material source inventory plus this optimization, so concurrent changes cannot inflate its measured gain. The subsequent rebase changes no renderer, graphics or Liquid source files. The captured and rebased iOS apps are retained with their executable hashes.

## Taps, touch time and the toggle track, 2026-11-17

The simulator is a fresh iPhone 17 Pro, iOS 27.0 (24A434), 402 × 874 points at 3×. Every native reference here was captured again on 2026-11-17; the October artifact directory no longer exists. The machine ran other builds during the captures, with a load average near 800, so the recordings say nothing about frame rate.

The 41-state static comparison of main `7171d6b33` gives the per-case mean RGB difference that `compare_controls.py` now reports beside the unequal-pixel count. Toggle and slider rest states measure 0.06–0.23. The worst cases are the dark card on the checkerboard (19.17), the light card on the checkerboard (5.65), the light card on white (3.32), the light grouped menu (2.22) and the dark prominent button (2.06). The earlier 4.94 for the dark checkerboard card used another crop and cannot be compared.

`NativeToggleTapMotionTests` and `NativeSegmentedTapMotionTests` add a 100 ms tap to the drag captures. The native toggle tap shows three behaviors the drag hid:

- The lens stays lifted for 225 ms from touch-down before its release springs start. A drag held longer releases on lift-off. The release springs themselves already matched: the width fits ω 13.4 rad/s at damping ratio 0.70, the white fill ω 15.0 at 0.98.
- The track recolors on commit by sliding a strip ten tracks wide under the track: one track of the on color, eight of a linear blend, one of the off color. Its travel fits a spring of ω 10.4 rad/s and damping ratio 1.08 over 144 frames of the tap and drag traces, with RMS 0.0069. The previous 260 ms ease-out tween turned the track blue about twice as fast: 47 levels of red ahead at 0.3 s. The strip now leaves 9–14 levels, one frame of recomposition after the release.
- The thumb travels to the on side on a spring of ω 24 rad/s and damping ratio 1.14, close to the existing glide.

The native segmented tap leaves the lens in place while the finger is down on another segment and dims that segment's label to about 65% over 150 ms. On release, the lens lifts and travels there; a spring of ω 14.4 rad/s and damping ratio 0.86 fits its center with 3.2 pt RMS over a 200 pt travel. Cranpose moved the lens under the finger at touch-down. It now dims the label, keeps the lens, then lifts it for the minimum lift on the way. The tab bar keeps moving its lens on touch-down, as the iOS tab bar does.

`NativeSliderTapMotionTests` and `NativeSliderTrackTapMotionTests` tap the slider for 100 ms on its thumb and on its track. The tap on the track moves nothing and lifts no lens. The tap on the thumb lifts the lens with the springs of the toggle and holds it for the same time. The time from the start of the lift to the start of the release, from a fit of those springs to the width in each display frame of iOS 27.2, is 201 and 228 ms for the slider, 225 ms for the toggle, 207 and 222 ms for the segmented control. The display of the simulator shows a frame each 16.7 ms, so one hold of 225 ms fits all five. The lift starts between 6 ms before and 28 ms after the time of the touch itself, and between 13 ms before and 10 ms after the app received it. An animation that starts at the receipt of a touch, as in Cranpose, lies within that spread.

The iOS touch router had no sample time, so drag velocity on iOS came from frame times. A gesture recognizer on winit's view now records `UITouch.timestamp` for every touch before the view takes it. The forward slider capture settles with its fill ending at 277.67 pt, against 276.67 natively; before the change it stopped at 273.67. The reversed holdout path settles at 173.67 pt in both apps, where this file earlier recorded 0.49645 against 0.469973.

The renderer dropped a layer's color filter on text with its own span color: the segmented label dim reached the scene, never the pixels. `text_layer_color_filter` reproduces it with black text under a half-alpha modulation and a red tint.

## System Tint Amount, 2026-11-17

iOS 27 sets the Liquid Glass tint in Settings > Appearance > Liquid Glass > Tint Amount. The simulator default is 50%; the setting is stored only once edited. The iPhoneOS 27.2 SDK has no public API that reports it: `UIGlassEffect` offers the regular and clear styles only. `capture_controls_at_tint.sh` captured the 41 native control states at 0%, 25%, 50% and 100%.

Native at each tint against native at 50%, mean RGB difference:

| State | 0% | 25% | 100% |
| --- | --- | --- | --- |
| Dark card on the checkerboard | 6.77 | 3.38 | 17.79 |
| Light card on the checkerboard | 6.08 | 2.98 | 4.85 |
| Dark button on the checkerboard | 1.01 | 0.48 | 2.42 |
| Light button on the checkerboard | 0.89 | 0.44 | 0.74 |

Every state over a plain background stays within 2 levels at every tint, with no visible pixel. The menus change by the same amount between any two captures, including 0% against 100% where the grouped menu differs by 0.17 and no visible pixel; that difference is capture timing, not tint.

Cranpose's cards, buttons, search fields and menus ignore `LiquidThemeSpec::glass_tint_amount`; only the tab bar reads it. Cranpose against native at each tint, mean RGB difference:

| State | 0% | 25% | 50% | 100% |
| --- | --- | --- | --- | --- |
| Dark card on the checkerboard | 15.97 | 17.29 | 19.17 | 26.83 |
| Light card on the checkerboard | 4.99 | 4.42 | 5.65 | 8.52 |
| Dark button on the checkerboard | 1.08 | 0.62 | 0.59 | 2.69 |
| Light button on the checkerboard | 1.04 | 0.61 | 0.33 | 1.00 |

The dark card is far from iOS at every tint, so its excess color is no setting artifact. The light card matches best at 25%, the buttons at 50%. The light card face on white now draws 254 as iOS does (247 before); the GPU tone test holds every neutral sample within 5 levels.

Two captures of the same Cranpose build give 11.5 and 13.5 for the mean difference after the release, with the frames aligned on the release. In the second, the touch-down reached the app 25 ms late: UIKit stamped the release 167 ms after the touch-down, while the app received it 142 ms after. The motions start from the delivery time, so the 225 ms minimum lift ended 20 ms later. One toggle tap capture cannot resolve a change smaller than 2 levels.

The branch's final build on the same simulator, mean RGB difference against native at 50%: the light card on white 0.85 (3.32 on main), the light card on the checkerboard 6.03 (5.65), the dark card on the checkerboard 19.17 (19.17). The 41 states hold 5,729,403 unequal pixels against 6,063,197 on main. The toggle tap scores 9.20 over the whole capture and 11.47 after the release (11.70 and 16.11 on main); the segmented tap 0.685 and 0.862 (0.867 and 0.997 on main).

## Standard controls, 2026-11-18

The same simulator captured the stepper, page control, progress bar, spinner, gauge, disclosure group and text field in both apps: light and dark, solid and checkerboard, at the values the tests name. `pixel_probe.py` read the geometry and fitted the fills below.

- Stepper: a 93 × 32 capsule. The fill is (58, 58, 71) at 8.6% in light mode and (231, 231, 241) at 7.7% in dark mode, fitted over the checkerboard with an RMS under 0.3 levels. It is not a semantic iOS fill: `tertiarySystemFill` darkened the dark checkerboard where iOS lightens it. A 1 point rule 24 points tall splits the halves. The minus and plus are 40/3 points long and 5/3 thick, centered at x 23 and 209/3, y 16.
- Progress bar and gauge: the tracks are `systemFill` and `tertiarySystemFill`, fitted within 0.002 of alpha. The bar is 4 points tall; the gauge track is 16, with the label's line ending 32/3 points above it.
- Spinner: the medium wheel is 20 points with spokes 2.5 wide from radius 10/3 to 10. The large wheel is 35 points with spokes 5 wide from radius 29/6 to 17.5, at the top leading corner of a 37 point frame. The spoke alphas step by 0.146 from 0.854 to the 0.27 floor; no spoke is opaque.
- Disclosure group: the closed chevron ends 2/3 point from the trailing edge and turns about the center of a 32/3 point frame. The label row is 27 points and the content starts 1 point below it.
- Text field: the system background fills it, white or black. The placeholder starts 22/3 points from the leading edge. iOS curves the 5 point corners over 23/3 points of each edge; Cranpose draws circular arcs.
- Page control: dots 23/3 points across at a 53/3 pitch, the others white at 45%. On a light solid backdrop the dots are invisible in both apps.

Mean RGB difference against native, before and after the fixes:

| State | First build | Fixed |
| --- | --- | --- |
| Text field, light checkerboard | 7.98 | 0.045 |
| Text field, dark checkerboard | 15.81 | 0.054 |
| Disclosure group open, light solid | 1.4 | 0.116 |
| Stepper, dark checkerboard at 0.5 | 0.35 | 0.038 |
| Large spinner, light solid | 0.2 | 0.165 |
| Gauge full, dark solid | 0.371 | 0.077 |

The gauge's label gap was 2/3 point short, which moved its track 1/3 point up across all 300 points; the gap is now 32/3. All 68 states are within 0.18. The worst are the large spinner's four states, whose remainder is the animation phase at the capture. The page control dots sit 1/3 point higher than native, because UIKit snaps each dot to the pixel grid.

## Wheel, pop-up and color well, 2026-11-18

This section describes the wheel of UIKit. The note on the wheels under "Motion of the standard controls, native" holds the one of SwiftUI and the numbers of iOS 27.2.

iOS draws a picker wheel twice. Rows outside the band sit on a cylinder seen in perspective, in the label color at 36%, which falls to nothing between 50 and 108 points from the middle. Inside a lens 34 points tall the same rows lie flat, larger and opaque, so a row crossing the lens edge changes size and color at that edge. A UIKit wheel held half a row off rest shows both halves of one label at once. Both layers turn together at a 32 point pitch.

A fixture whose seven rows all read "Grape" fixed the cylinder: one least-squares fit of the row offsets, heights and widths gives radius 93 and camera distance 1340. Outer labels are 21 points and lens labels 23.5. The band behind the lens is 30 points tall with 13 point corners, 9 points in from the picker's sides, in the quaternary fill: (116, 116, 128) at 8% light and (118, 118, 128) at 18% dark.

Cranpose draws the wheel's text in one draw pass: the outer rows twice, clipped above and below the lens, then the lens rows clipped to it. A flat list of empty rows takes the drags and flings. Row positions match native within 1 point and their darkest pixels within 5 levels. Each label is about 2 points wider than native: the reference binary registers the system font at optical size 17, so 21 and 23.5 point text keeps the wider spacing of that size. The wheel states differ by 0.67 to 2.15 mean RGB.

The pop-up button is the accent body text, then after 19/3 points an up chevron over a down chevron 26/3 points wide and 38/3 tall with a 4/3 point stroke. The color well is 28 points across: a 3 point ring of every hue, its hue turning clockwise from red at three o'clock, a clear 2 point gap and a swatch of radius 9. Its states differ by at most 0.041.

The native 24-hour time picker right-aligns its hours, ending at x 171.67, and left-aligns its minutes from x 220. It pads its hours to two digits and shows no colon.

## Time picker columns, 2026-11-18

The native accessibility tree gives the time picker's wheels. The picker is 320 points wide. Its wheels stand 5 points apart, centered as a group: on a 24-hour clock hours take 59 points and minutes 50; on a 12-hour clock (en_US) hours take 55, minutes 50 and the day half 65. Minutes and day halves sit centered in their wheels. Hours sit right-aligned: their ink ends 25 points from the left of their wheel above and below the lens and 27.67 points from it inside the lens, on both clocks. Liquid ends the hours' text box at 26 and 28.6 points. A box ending at 26.2 and 29.3 puts the ink edge on native's but raises every state's difference by 0.01 to 0.03, because Liquid's "1" is narrower than native's.

| State | Centered wheels | Measured wheels |
| --- | --- | --- |
| 24 hours, light solid | 1.466 | 0.980 |
| 24 hours, dark solid | 1.643 | 1.121 |
| 24 hours, dark checkerboard | | 0.535 |
| 12 hours, light solid | | 1.107 |
| 12 hours, dark solid | | 1.242 |
| 12 hours, dark checkerboard | | 0.597 |

The remainder is glyph shape: the reference binary's font differs from native at these sizes, and Liquid's lens text sits 2/3 point below native's.

## Control group and content-unavailable view, 2026-11-18

SwiftUI's `ControlGroup` outside a toolbar draws one capsule 32 points tall in the tertiary fill (12% light, 24% dark), split into equal parts with no divider. Each label sits centered in its part, in the label color, at 13 points: its width and cap height are 0.889 of the same label at 15. `LiquidControlGroup` matches its text positions to the pixel; its states differ by 0.18 to 0.28.

`ContentUnavailableView` sets its title and description in the 20 point title 3 size at the regular weight, the title in the label color and the description centered in the secondary label color, then its actions 89/3 points under the description. Its borderless action reads at 15 points in the accent color. The title's cap top sits at y 406 and the action's at 485.67 in a view 320 points wide centered in the safe area. `LiquidContentUnavailableView` places the action to the pixel; each line is about 3% wider than native, as the reference binary keeps the spacing of optical size 17. Its states differ by 0.88 to 2.55.

A view with a symbol sets the title in bold. The `photo` symbol takes 46.33 by 36 points in the secondary label color. The title's cap top stands 83.2 points under the top of the symbol.

## Alert, native, 2026-12-24

SwiftUI's `.alert` with a destructive and a cancel button on the iOS 27.2 simulator at 3x (`alerts-27.2` and `motion-dialogs` of the evidence folder). The alert dims the window with black at 20% in light mode and at 48% in dark mode. Its card is 320 points wide and 172 tall, in the middle of the safe area, with continuous corners of about 34 points. The title is 17 points semibold and starts 30 points in from the left edge. The message has lines of 15 points, 20 points apart, in the secondary label color. The two buttons are capsules 140 points wide and 48 tall, 8 points apart, 16 points in from the sides and the bottom. Their labels are 17 points medium. The cancel button is on the left in the accent color, the destructive one on the right in red. Three actions stand in a column, 8 points apart, each 288 points wide.

The glass is that of a menu. A capsule takes 31 levels from each channel of a light face and adds 28 to each channel of a dark one, over any screen. The shadow is a Gaussian with a sigma of 15 to 16 points and an opacity of 0.10 to 0.11, 8 points down. It is wider than a menu's.

## Popover and confirmation dialog, native, 2026-12-24

SwiftUI's `.confirmationDialog` presents a popover from its source view and adds no scrim. The card is 240 points wide and 172 tall with corners of 34 points and the glass, the shadow and the capsules of an alert. The one capsule is 208 by 48 points, 16 points in from the sides and the bottom. The cancel action has no button. Readers find a dismiss region over the screen behind.

The tail is 13 points high. Each side is a line that stands 0.92 across for each point along the axis. The tip has a radius of 2.67 points, and an arc of 8.33 points joins each side to the card. This outline fits native's within 0.38 pixels.

Three sources fix the placement. A 300 by 44 source in the centre puts the card above it, the tail pointing down at the middle of the source's top edge. A 44 point source 24 points from the left edge puts the card right of it with the tail pointing left, the card centred on the source vertically. The same source 24 points from the right edge puts the card left of it. A side wins over above when the card fits beside the source.

## Liquid alert, popover and confirmation dialog, 2026-12-24

`LiquidAlertDialog` and `LiquidPopover` draw the menu's glass with the wider shadow. The glass shader takes the tail as a part of the card's outline (`GlassTail`), so the lens, the rim and the shadow follow it. The content of a popover lies on the glass and not in it, so that a capsule adds its light to the face. In dark mode the capsules draw with `BlendMode::Plus`, in light mode with black at 14%, which leaves at most 4 levels to native's 31.

The mean RGB difference against native over the whole width, y 330 to 570 points for the alert and 230 to 480 for the confirmation dialog:

| State | Light | Dark |
| --- | --- | --- |
| Alert over the checkerboard | 2.59 | 2.21 |
| Alert over a flat screen | 1.72 | 1.31 |
| Alert with three actions | 1.86 | 1.01 |
| Confirmation over the checkerboard | 2.28 | 3.30 |
| Confirmation over a flat screen | 1.54 | 1.18 |

These things differ:

- The corners are arcs of a circle. Native's are continuous.
- The message is the secondary label color of the theme. Native's adds light in dark mode and is dimmer over a black screen, 107 against 154.
- The destructive ink is right over a white and a black screen. Over a bright screen in dark mode native's is lighter.

The tail costs a glass without one nothing: the general pipeline leaves it out like every folded one, and the folded pipeline without a tail keeps main's 1,530 optimized SPIR-V instructions. A tailed material takes a pipeline of its own, 2,133 instructions folded.

## Toolbar, native, 2026-11-18

A `UINavigationController` bottom toolbar on the iOS 27 simulator at 3x draws every item on a glass capsule 48 points tall, from y 798 to 846 on the 874 point screen. The capsules sit 28 points in from the screen's sides and bottom, over the 34 point home indicator inset, and 12 points from the next capsule. A text item takes a capsule of its own, even beside another text item or an icon: its label is 17 points in the label color, its capsule reaches 16 points past the label's advance on each side (Edit 62.33, Share 77.33, Delete 82.67). A prominent item fills its capsule with the accent, (0, 135, 253) in light mode and (0, 145, 255) in dark mode, under a white semibold label.

Adjacent image items share one capsule. One is a circle of 48 points, two take 105 and three 165: 60 points a member less 15. Their glyphs sit at 25.17, 79.83 and 136.83 points from the leading end of the three-member capsule, nearer an equal split (27.5, 82.5, 137.5) than an even step from the ends.

## Liquid toolbar, 2026-11-18

`LiquidToolbar` lays the capsules out by that rule; its icons split their capsule equally. A text item is a glass button with the toolbar's height and padding, so it presses like one. Against native over 4 variants, 2 schemes and 2 backdrops, the text and prominent variants differ by 0.46 to 2.60 and the icon variants, then with filled Material glyphs, by 3.06 to 5.67. `icons::SHARE_OUTLINE`, `TRASH_OUTLINE`, `FOLDER_OUTLINE` and `PLUS_OUTLINE` now follow the outlines of the SF Symbols. Native spaces its icons by their widths, so our share icon stands 1.3 points to the right of native's and the trash icon 0.3 points to the left. The light capsules also lack native's gray rim.

The dark prominent fill now keeps the accent at full strength over a dark backdrop. It was 65% of the accent, (0, 94, 166). The dark prominent button moves from 2.06 to 0.13 against native, and the dark prominent toolbar item reads 0.46. The filter chip, whose selected glass is the prominent one, differs by 0.12 to 0.34 over its eight states; the dark selected chip reads 0.12.

## Toolbar under a finger, 2026-12-23

`testToolbarPress` holds a finger on the first icon of a pair for 0.8 seconds, slides it to the second one and lifts it, then holds one on a text item, on iOS 27.2.

- A capsule grows as a whole by 16 points in its width and by the same share in its height, the pair of icons as a text item: the pair from 105 by 48 to 121 by 55.7, Edit from 62.3 to 78.3. A press on one icon lifts the other with it.
- A light of the finger lies over the whole capsule, over its glass and its ink. The black ink under the finger reads 106. The ink of the icon 54 points away reads 46. The light follows the finger along the capsule: after the slide the second icon reads 94 and the first 70.
- The capsule is back at its size 0.12 seconds after the lift and swings by 1 point past it. The light fades in 0.5 seconds.

The icons of a `LiquidToolbar` press so too, with the glass and the light of its text items. The action of the icon on which the finger went down runs at the lift, as long as the finger is within 70 points of the capsule. No capture shows which icon runs in native after a slide.

## Swipe actions, native, 2026-11-18

A plain `UITableView` row 300 by 44 points, its trailing actions Delete (destructive) and Flag (orange) and its leading action Pin (blue), on the iOS 27 simulator at 3x after an XCTest drag of 200 points. Each action is a pill 35 points tall inside the row, filled with the system color under a white 13 point label at the regular weight: red (255, 56, 60) and (255, 66, 69), orange (255, 141, 40) and (255, 146, 48), blue (0, 136, 255) and (0, 145, 255) in light and dark mode. The pills sit 10 points from each other, from the row's edge and from the content. Flag and Delete both take 63 points, the width of Delete's label and 12 points on each side; Pin alone takes 43. The content slides by the pills and their gaps, 156.67 points for the trailing pair and 63 for Pin: the closed separator spans 67 to 335, the open ones end at 178.33 and start at 130.

## Liquid swipe actions, 2026-11-18

`LiquidSwipeActions` lays the pills out by that rule and moves its content with `Modifier::anchored_draggable`, Compose's anchored drag: a release faster than 125 points a second goes to the next anchor in its direction, a slower one to the closest. Against native over the open trailing and leading states, 2 schemes and 2 backdrops, the eight states differ by 0.12 to 0.24, and every pill edge lands within a third of a point. What closes an open row besides a tap and a swipe is not captured yet.

## Swipe actions in motion, native, 2026-12-23

`testSwipeRow` and `testFullSwipe` drag the row on the iPhone 17 Pro simulator with iOS 27.2, at 60 frames a second. `testSwipeRow` runs with `performsFirstActionWithFullSwipe` off, `testFullSwipe` with it on. The offset below is the way of the content from its rest.

- The content follows the finger one to one after a slop of about 25 points. A release moves it on a spring with a rate of 12.8 a second, a stiffness of 164, and a damping ratio of 1.0.
- The pills stay in their places while the content uncovers them. A pill whose place the content uncovered by a share `s` has the opacity `(s - 0.48) / 0.51`. Its size goes to `(s - 0.4) / 0.6` on a spring with a rate of 22.7 and a damping ratio of 0.8.
- A release takes all pills of the row in or out together: the size on a spring with a rate of 13 and a damping ratio of 0.70, the opacity with 13.5 and 1.05.
- Without a full swipe the content moves by 0.27 of the finger past the open row. The pills grow about their middles, labels and all: with the content 179.7 points aside, where the open row has 156, a pill is 1.107 times its size. The gaps share the rest evenly.
- With a full swipe the content follows the finger past the open row. The first pill grows by that way toward the content and keeps its label in its middle. The other pill moves with the content. Its opacity is 0.56 as the content passes the open row and 0.47 when it is 40 points further.
- At a finger offset of 214 points of 300 the first action arms. The content goes 55 points ahead of the finger within 0.1 seconds, and the label moves to the end of the pill beside the content. The other pill fades to 0.3. From there the content moves by 0.3 of the finger.
- A finger that comes back below that offset disarms the action. The content keeps the 55 points until the finger lifts.
- A lift with the action armed runs the action and closes the row.

## Liquid swipe actions in motion, 2026-12-23

`LiquidSwipeActions` takes these numbers. A row runs its first action after a full swipe, as SwiftUI's `swipeActions` does, unless its scope calls `allows_full_swipe(false)`. The anchored drag moves on the spring of the row, `AnchoredDraggableState::with_snap_animation_spec`, and `Modifier::anchored_draggable_with_fling_behavior` hands the release to the row. The slop is Cranpose's touch slop and not the 25 points of UIKit.

## Context menu, native, 2026-11-18

`testContextMenu`, `testContextMenuNearBottom`, `testContextMenuNearLeft`, `testContextMenuPreview` and `testContextMenuLeftOfMiddle` hold a 160 by 100 tile for 1.2 seconds, then capture its context menu at rest. The tile's centre sits at the press point: (201, 451), (201, 781), (91, 451), (201, 451) under a custom 240 by 160 preview, and (130, 451).

- The rest of the screen dims with black, 20% in light and 48% in dark: the checkerboard reads 0.80 and 0.52 of its undimmed value in every channel, with every square edge as sharp as before. Nothing blurs.
- The tile lifts at 1.15 times its size about its centre, 184 by 115, and keeps its own corners, 16 points scaled to 18.4. A soft shadow follows its rounded outline: the light backdrop reads 30 levels darker at the edge, 22 levels at the corner and 7 levels 27 points out. Along the sides that is a Gaussian of a sigma of 22.4 points. Ours has a radius of 41 dp, which the lift scales with the tile: 30 levels at the edge, 10.5 at 20 points where native has 11, and 6 at 27 points.
- The lifted tile keeps 16 points inside the safe area. Near the bottom it rises from a centre at 781 to 766.5, its bottom edge at 824, 50 points above the screen's edge. Against the left edge it moves from x 11 to 16.
- A custom preview keeps its own size, 240 by 160, centred on the tile, with its corners rounded by about 32 points.
- The menu is the pull-down menu's panel: 250 by 146, rows 42 points apart, 10 points of inset at the top and bottom, labels at 29 points from its left edge, Delete in red. It sits 16 points below the lifted tile, or 16 points above it when no room is left below. Its rows keep their order on both sides.
- The menu centres on the lifted tile when that keeps it 16 points inside the screen. Otherwise it lines up with the tile's edge on the side without room: at 38 for the tile lifted to 38..222, where a centred menu would start at 5.
- The menu's glass samples the lifted tile: blue runs into its top edge over the tile.

## Context menu gesture, native, 2026-12-23

These numbers come from recordings of the iPhone 17 Pro simulator on iOS 27.2, with the touch times of the app beside the video. The recordings, the touch traces and `menu_motion.py` lie in `/Users/s/Cranpose-evidence/liquid-ios27`.

- The tile starts to grow 170 to 190 ms after the touch goes down. It is 160 points wide at rest, 163.7 at 300 ms, 169.5 at 500 ms and 173 at 700 ms.
- The menu opens 735 to 757 ms after the touch goes down, in four recordings. The tile then reaches 184 points and the screen its full dim within 200 ms. Both follow a critically damped spring with a stiffness of about 850: 53 % of the way after 61 ms, 88 % after 140 ms.
- The menu grows out of the lower edge of the tile as a whole, its rows with it. It is at 0.79 of its size after about 33 ms, at 0.86 after 67, at 0.95 after 100 and at 0.99 after 133.
- A touch outside closes the menu as it goes down. The dim is at half after 100 ms, at 0.19 after 167 and at 0.06 after 233. That is a spring with a stiffness of about 400. The tile shrinks with it.
- The tile shows through for 100 ms as the menu opens and closes: native blends a picture of the tile into the tile. Ours moves the tile itself and stays opaque.
- The finger that opened the menu moves over its rows. A gray capsule marks the row below the finger and moves from row to row.
- A lift outside the menu, on a disabled row or without a slide leaves the menu open.
- No capture shows the lift that runs an action. The synthesized touch of XCTest marks the row below it and leaves the menu open at its lift.

## Liquid context menu, 2026-11-18

`LiquidContextMenu` lifts its content by that rule, and `LiquidContextMenuWithPreview` lifts a preview of its own. A long press moves the content into an overlay, so it keeps its state, and dims the screen. `LiquidMenu` opens beside it under `LiquidMenuPlacement::BesideAnchor`, 16 points away. In all five variants the twin's lifted tile and preview land on native's pixels, and every menu edge lands within a third of a point of native's.

The tile grows under the finger by native's curve, from 180 ms after the touch to 1.095 times its size at 750 ms. A lift, a slide or a scroll before that takes it back. The menu opens after 750 ms, native's time. The tile and the dim go on from there by native's two springs. The menu grows out of the middle of the tile with them: at the share `p` of the way it has `0.27 + 0.73 p` of its size and the opacity `p`. The press that opened it keeps the menu's rows below it: a slide of more than 12 points chooses a row, and the lift runs it.

The menu's glass mixes two blurs of the backdrop, as the sheet's does: one of a sigma of 6 points and, to 60%, one of 36. The wide blur stays in place under the refraction, so the blue of the lifted tile is strongest at the menu's edge. A blur that follows the refraction puts the blue 8 points below the edge. Blue minus red under the middle of the lifted tile, over the solid backdrop:

| Points below the top edge | 1.3 | 4 | 8 | 16 | 24 | 32 |
| --- | --- | --- | --- | --- | --- | --- |
| Native, light | 50 | 49 | 40 | 27 | 20 | 13 |
| Through the refraction, light | 6 | 14 | 18 | 11 | 2 | 0 |
| In place, light | 43 | 41 | 34 | 17 | 4 | 0 |
| Native, dark | 69 | 60 | 48 | 32 | 24 | 16 |
| Through the refraction, dark | 7 | 13 | 15 | 10 | 3 | 0 |
| In place, dark | 51 | 43 | 33 | 17 | 4 | 0 |

The blue reaches less deep than native's. The renderer's widest kernel ends 128 pixels from its middle, 42.7 points on this phone, where a blur of a sigma of 36 points needs 108.

Over the dimmed checkerboard the label of a destructive row has native's color in light. In dark native lights the red with the glass behind it: (255, 69, 58) over black reads 83 in green, over the checkerboard 119. Ours keeps 83 over both. The section titles are medium, black to 40% in light and white to 34.5% in dark.

Mean RGB difference against native on iOS 27.2, x 0 to 402 by y 110 to 840 points for the context menu and y 100 to 700 for the pull-down menu. The twin rendered at 3x with a density of 3:

| Menu | Light solid | Light checkerboard | Dark solid | Dark checkerboard |
| --- | --- | --- | --- | --- |
| Context menu, in the middle | 0.71 | 0.89 | 0.58 | 0.68 |
| Context menu, near the bottom edge | 0.60 | 0.74 | 0.47 | 0.63 |
| Context menu, against the left edge | 0.68 | not captured | not captured | not captured |
| Context menu, custom preview | 0.70 | not captured | not captured | not captured |
| Context menu, 71 points left of the middle | 0.69 | 0.88 | 0.57 | 0.67 |
| Pull-down menu | 0.49 | 0.81 | 0.21 | 1.15 |
| Pull-down menu, with sections | 0.77 | not captured | 0.37 | not captured |

The rest lies on the edges of the labels and at the corners: native's are continuous, on the menu and on the lifted tile, and ours are circular. The simulator drew the native pictures. A phone may blur in another way.

## Scroll edge effect, native, 2026-11-18

`testScrollEdge` captures each `scroll-edge` variant one second after launch, on the solid backdrop; `testScrollEdgeDragged` scrolls the variants at rest by a slow drag and captures them 0, 1, 3 and 7 seconds after the release. `scroll_edge_profile.py` reads each point row: the black and white columns give the tint and how much of it the effect lays over the content, and the two stripe periods give the blur.

- At rest the content starts below the status bar and the effect shows nothing over the backdrop.
- The automatic style under the bare status bar is soft. In light it only blurs: black stays 0 to 2 and white 254. The blur holds a sigma of 6.5 points over the top 18 points and falls to 0.4 at 60, where the effect ends at the safe area's 62 points. In dark it also lays black over the content, 46% at the top falling to nothing at 60, under a sigma of 5.9 points.
- The soft blur is not one Gaussian: in its lower half the 3 point stripes keep up to 57% of their contrast where a Gaussian of the 12 point stripes' sigma keeps 13%. It fits a blend of the sharp content and a blur of half the top radius, then of that blur and the full one.
- The hard style frosts evenly: white over 54% of the content and a sigma of 6.35 points in light, gray 14 over 60% and 5.8 points in dark. A one pixel line ends it at the safe area: black at about 10% in light, white at about 10% in dark.
- Under a navigation bar or a custom bar (`UIScrollEdgeElementContainerInteraction`) the effect grows to the bar's bottom edge, 116, 106 and 162 points, in either style. It frosts as the hard style does and blurs less over its lower third: the sigma falls to 5.0 to 5.5 points and the 3 point stripes show through at 20%.
- No variant draws a bottom effect, neither under the home indicator nor under the toolbar. With the toolbar shown, a drag turns the top effect into the frost, with a sigma of 7.0 points in light and 6.5 in dark, and it stays so over the 7 seconds captured.

## Liquid scroll edge effect, 2026-12-23

`LiquidScrollEdgeEffect` draws three styles over the content under it. The soft style blurs through `GradientBlurLevels::SharpAndHalf`, a gradient blur whose renderer blurs only the wide and the half level and whose rows under half the radius blend the sharp content with the half level. Its `GradientBlurProfile` holds the start radius over the outer quarter and eases to nothing at the inner edge. In dark a gradient of black follows native's dim. The hard style is a backdrop blur under the measured tint and the one pixel line. The bar style is the hard frost through `GradientBlurLevels::SharpAndWide`, which blurs the wide level alone. From 60% of the bar's height on it lets a growing share of the sharp content through, up to 16% at the line. `LiquidNavBar` draws the bar style once its content scrolls.

Mean RGB difference against native on iOS 27.2, x 0 to 402 by y 0 to 170 points without the status bar's clock and icons, for the bottom bar y 700 to 874 without the home indicator. The twin rendered at 3x with a density of 3:

| Variant | Light | Dark |
| --- | --- | --- |
| At rest | 0.015 | 0.000 |
| Automatic, under the status bar | 1.303 | 1.074 |
| Hard, under the status bar | 0.733 | 0.513 |
| Navigation bar, 116 points, in both styles | 2.992 | 2.366 |
| Custom bar, 106 points | 2.225 | 1.597 |
| Custom bar, 162 points | 3.941 | 3.030 |
| Custom bar at the bottom, 78 points | 1.770 | not captured |

The twin draws no title in the navigation bar case. Its hard style reads a sigma of 6.36 points in light and 5.68 in dark against native's 6.35 and 5.80. Close to the lower edge of the 116 point bar the 12 point stripes read a sigma of 5.38 against native's 5.19, at that of the 162 point bar 5.41 against 5.44.

The share of sharp content that fits native best differs between the bars, by least squares over each row:

| Share of the bar's height | 0.70 | 0.75 | 0.80 | 0.85 | 0.90 | 0.95 |
| --- | --- | --- | --- | --- | --- | --- |
| 116 points, light | 0.035 | 0.069 | 0.108 | 0.154 | 0.185 | 0.204 |
| 106 points, light | 0.022 | 0.035 | 0.065 | 0.100 | 0.130 | 0.152 |
| 162 points, light | 0.005 | 0.013 | 0.023 | 0.054 | 0.089 | 0.111 |
| 78 points at the bottom, light | 0.074 | 0.092 | 0.107 | 0.119 | 0.129 | 0.136 |

The shares in dark lie 0 to 0.03 above these. The bar style takes their middle. Without that share, the bars differ by 0 to 0.25 more over the rows below the status bar.

The remaining difference is the shape of the blur, in every style. Native's frost over the stripes is a sum of two Gaussians. The narrow one has a sigma of about 3 points and the wide one of about 28. In light each channel moves part of the way to the wide blur where that is lighter. The pane of the Liquid glass has these parts too.

A renderer that drew the wide blur as a small picture and mixed it into each blurred level brought the automatic style from 1.303 to 0.999 in light, the hard one from 0.733 to 0.408 and the navigation bar from 2.992 to 2.004. On the Mate 20 X the page under a bar then took 7.4% more GPU cycles a frame, with a picture of half the size 4.5%. The read of the picture alone takes 3.1%. The limit was 3%, so every style keeps its one blur. The commits are on the branch `dsamoylenko/cranpose/main/liquid-edge-tail`.

The simulator drew these pictures. A phone may blur in another way: a picture of `scroll-edge` variant 6 in light from an iPhone would settle it.

## Sheet, refresh and date picker, native, 2026-11-18

`testSheet`, `testRefresh` and `testDate` capture each case one second after launch. `compare_controls.py` compares the sheet and the refresh below the status bar, y 50 to 874 points, and the date picker over y 280 to 620.

- The medium sheet floats: a glass card inset about 8 points from the sides and the bottom, with corners of about 38 points and its grabber at the top. The large sheet is an opaque card from the status bar's bottom edge, 62 points, with the same corners and no grabber. Both dim the screen behind them.
- While it refreshes, the list rests 60 points down: the first row spans 121 to 173. The spinner is the medium activity indicator's wheel at 1.45 times its size, tips at 4.8 to 5.6 and 14.1 to 14.8 points from its centre and spokes 3.6 points wide, centred at 201 by 91.8, in the middle of the gap. Rows are 52 points tall, their labels and separators 20 points in from both sides; the separator is 1 point of gray 232.
- The graphical date picker starts its weeks on Monday, names the weekdays in capitals (MON to SUN), heads the month with "January 2026" and a chevron in the accent, and fills the picked day with a black circle in light mode.
- On iOS 27.2 the calendar has a header 44 points tall with the month in 17 point semibold type. The weekdays stand under it in 13 point semibold capitals, (138, 138, 142) in light and (141, 141, 147) in dark. The days are 20 point digits in the color of labels. The columns are 44 points wide and the weeks stand 44.33 points apart. The picked day fills a circle 44 points wide with the color of labels, and its digits have the opposite color and more weight. The chevrons have the accent color.

## List rows, native, 2026-12-23

`testListRows` and `testListRowMargins` capture three rows of plain and inset grouped tables on the iPhone 17 Pro simulator with iOS 27.2. No height is forced on a row.

- A row takes 52 points: 51 of its content and a separator of 1 point at its bottom. The separator is (232, 232, 232) in light, (42, 42, 44) in a dark plain table and (56, 56, 59) in a dark grouped one.
- The text starts 16 points from the edge of a table 300 or 320 points wide, and 20 points from the edge of one 340 to 402 points wide.
- The separator starts below the text. In a plain table it ends 8 points before the edge of the table, and 16 points before the edge of the 402 point screen where that is further in: 10 points before the edge of a 390 point table in the middle of the screen, 12.5 of a 395 point one and 16 of a 402 point one.
- An inset grouped table as wide as the screen stands on (242, 242, 247) in light and black in dark. Its card spans x 16 to 386, with corners of about 26 points, in white or (28, 28, 30). Its separators keep 20 points from both sides of the card. The last row draws none.
- An inset grouped table 300 points wide has no card: its rows span the whole table, lines of full width stand above the first row and below the last, and the separators run as in a plain table.

## Liquid list rows, 2026-12-23

`LiquidListRow` takes the height, the margins and the separator of the rows above, from the width that it gets. The twin's cases, rendered with San Francisco at 3x, put every separator on the rows, the columns and the color of native's, in plain and inset grouped tables of both widths and in both schemes. The labels stand on native's rows, one pixel (0.33 points) further left. The separators of the eleven widths from 320 to 402 points start and end where native's do; two of them, at 375 and 385 points, end one pixel earlier. The plain cases differ by 0.15 (light) and 0.17 (dark) over y 180 to 600, all of it on the edges of the labels.

`LiquidListSection` draws the inset grouped card: flat, white or (28, 28, 30), with corners of 26 points and no shadow. Over the same region the grouped cases as wide as the screen differ by 0.15 (light) and 0.16 (dark), on the edges of the labels and by a thin line at the corners, because native's corners are continuous and ours are circular. The cases 300 points wide differ by 0.25 and 0.35: native draws no card there. Ours keeps its card on purpose, so a section looks the same at every width.

## Scroll edge effect on iOS 27.2, 2026-12-23

The same cases on iOS 27.2 read as on 27.0, but for two:

- A drag no longer turns the top effect into the frost. The dragged captures equal the programmatic one pixel for pixel over the effect 0, 1, 3 and 7 seconds after the release, bare, with a toolbar and with a tab bar.
- Two bars draw an effect at the bottom edge: a custom bar with a `UIScrollEdgeElementContainerInteraction`, in either style, and SwiftUI's `safeAreaBar`. It is the frost of the top bars, from a hairline at the bar's top edge to the bottom of the screen. A toolbar draws none, with or without `setContentScrollView`, and neither does a tab bar controller.

## Motion of the standard controls, native, 2026-12-23

`GestureMotionTests` recorded the iOS 27.2 simulator at 60 frames a second, with the touches of the same run beside each movie. The scripts of the fits lie in `liquid-ios27` of the evidence folder.

- Spinner: both sizes turn in 800 ms by 16 steps of half a spoke.
- Disclosure group: the row and its chevron drop to 20% as the finger lands. The angle of the chevron, the place of the row's label and the height of the group follow one critically damped spring of 0.5 seconds. The content is uncovered from its top and does not fade. When the group closes the content is gone at once.
- Popover: the card grows from the tip of its tail and is as opaque as it is large. A spring with a response of 0.35 seconds fits both ways, with a damping of 0.8 on the way in and 0.9 on the way out. The rest is 0.0067 of the size at most.
- Alert: with `p` for a critically damped spring of stiffness 522, the card has the scale 1.2 - 0.2 p and the opacity p. The screen behind it dims by 20% of p. It closes on the same spring without a change of size. The fill of a held action grows by 19 levels in light and falls by 14.5 in dark, from 30 to 120 ms after the touch. The card grows by 1.3% while a finger holds an action.
- Confirmation dialog: it grows from the tip of its tail and shrinks into it as the popover does.
- Stepper: the half under the finger changes at once. Each channel loses 20 levels in light and 16.5 in dark. A lift within half a second steps once. A held half steps every half second. After the fifth step it steps every fifth of a second, so the tenth step comes at 3.5 seconds. The lift then adds no step. A half that reaches its bound dims under the finger.
- Control group: a press shows the pill of a segmented control in the part under the finger. The pill lies 2 points inside the part. It fades in and grows from 0.9 of its size on a critically damped spring with a response of 0.2 seconds. It is gone 240 ms after the touch, also under a finger that stays. The label is semibold under the pill.
- Page control: about 180 ms after a touch a capsule of 108.33 by 25.67 points appears behind five dots. It blurs the backdrop with a sigma of about 30 points, raises its saturation and tints it. The other dots take the label color at a quarter. The capsule goes within 100 ms of the lift. A sliding finger turns a page for each pitch of the dots.
- Wheels: a fit of the cap tops and the baselines gives a cylinder of radius 93 for each of them. A finger changes nothing but the turn. The wheel of SwiftUI's `Picker` has 30.6 points from row to row and a lens 32 points tall. Its labels have 21 points inside the lens and outside it, so a row changes only its color at the edge. `UIPickerView`, the time picker and the open wheels of the date picker keep 32 points from row to row and the lens of 34 points with labels of 23.5. The band of both is a capsule as tall as the lens, 9 points in from the sides. The capitals stand 0.07 points above the middle of their row, in the lens of the time picker 0.29. A line box of San Francisco centered on the row puts them 0.36 and 0.75 points below it.
- The wheels of the months, the hours and the minutes turn on past their ends. The year of a date picker stays. On a 12-hour clock the wheel of the day's halves turns as the hours pass 12, while the finger still holds them.
- Pop-up button: a tap opens a menu 250 points wide with rows 42 points tall. The menu has one edge in common with the frame of the button, which is 34.33 points tall and reaches 12 points past the label and the chevrons. Near the bottom of the screen the menu opens up from the lower edge of the button. The options keep their order from the top. A row under the finger gets the highlight of the pull-down menu. The menu closes as the finger lifts.
- Text field: focus changes the caret alone. The caret is 2 points wide and 22 points tall with round ends, in the accent color. It blinks in a cycle of one second: on for 0.5 seconds, out in four steps by 0.65 seconds, back in four steps from 0.85 seconds.
- Text editor: the system background with square corners. Body text starts 5 points from the left and 8 points from the top. Its lines stand 22 points apart.
- Pull to refresh, the list: it follows the finger for 60 points. From there it stretches as a scroll view does, by `h * (1 - 1 / (0.55 * x / h + 1))` for `x` points of the finger and a view `h` points high. A released list loses 14.3% of its distance each frame, 9.26 a second. After the refresh it goes back in 0.3 seconds with an even start and end.
- Pull to refresh, the wheel: its middle stays 30 points under the top of the list's view. A pull lights the spokes clockwise. With `a` for the first spoke, spoke `k` has `a * (1 - k * (1 - a))`. `a` is a smoothstep of the travel from 9 to 174 points. The fit leaves 1.8 levels of 144.
- At a travel of 174 points the refresh starts, while the finger is still down. The full wheel then makes half a turn on a critically damped spring with a rate of 2.76 a second. On the same curve it fades into the turning wheel, whose head moves by a spoke every 125 ms. Each spoke behind the head is fainter by a seventh. The head has all of its light in a list that refreshes from the start and 56% after a pull, for the 1.6 seconds of the recording.
- A refresh that the app starts shows the full wheel in opaque black in both appearances, so a dark page hides it. It fades in over a quarter of a second. The turn and the fade into the turning wheel have a rate of 2.2 a second. The head has all of the light.
- At the end of the refresh the wheel shrinks and makes another half turn with the travel of the list. Its spokes keep their light.

- Toggle, the track: the blend between the two colors is even. The off color lets the backdrop through, and a gradient of straight colors between it and the on color reads up to 8% too dark on the way.
- Toggle, a refused change: `NativeToggleKeptMotionTests` taps a switch whose binding keeps its value. The lens lifts in its place and falls. The track keeps its color.

## Liquid motion of the standard controls, 2026-12-23

The controls run these laws. The track of the toggle draws the off color under the strip of the on color, whose blend runs to its own color without opacity. With the two releases aligned, the strip beside the lens reads 124/174/218 where native reads 126/175/217, 88/163/230 where native reads 96/164/226 and 36/147/245 where native reads 39/147/242. These things differ:

- Native's lens stays wide and pale as it falls. It blurs the track that it covers. Ours shrinks with a sharp edge.
- The first frame of an animation shows its start, so each motion begins one frame later than a native one.
- The card of an alert keeps its size under a finger.
- The capsule of the page control blurs and tints the backdrop without more saturation.
- The caret is a rectangle that is on for half a second and off for half a second. A fade would draw eight more frames a second while the screen rests.
- A finger that lands on a list on its way back does not stop it. The list follows from where it is as soon as the drag starts.

## Liquid refresh, 2026-12-23

Our list that refreshes differs from native's picture by 0.47 in light and 0.51 in dark, the mean of y 50 to 874 points. The rows make 0.42 and 0.46 of that. The two wheels have their heads on different spokes. With ours turned by six spokes, a square of 50 points round the wheel differs by 0.94 in light and 0.87 in dark. Native's wheel still stands about a degree before the end of its half turn there.

## Liquid sheet, 2026-12-23

Native's medium sheet on iOS 27.2 is a card over x 8 to 394 by y 415 to 866 points of the 402 by 874 point screen. It is the sheet of full width at a scale of 0.9602. The top corners have a radius of about 38.5 points, the bottom ones 52 to 54. The grabber spans x 172.33 to 229.67 by y 420.67 to 424.67. The large sheet covers the screen from y 62 in white or (28, 28, 30). The screen behind both is dimmed by 20% in light and 48% in dark.

The glass mixes two blurs of the dimmed screen, one of a sigma of 6 points and one of 28, half and half. A fit over the checkerboard leaves 0.8 to 0.9 levels, where one blur leaves 2.3 in light and 1.8 in dark. A black line two pixels wide stands outside the edge. Its opacity depends on the direction: 0.64 at the sides and 0.19 at the top and the bottom in light, 0.75 at the sides and none at the top and the bottom in dark. A light of one point lies inside the top and the bottom edge and fades over 8 points.

`LiquidModalBottomSheet` has the place, the scale, the dimming and the glass of the above. The twin rendered at 3x with a density of 3. Mean RGB difference over y 50 to 874 points:

| Detent | Backdrop | Light | Dark |
| --- | --- | --- | --- |
| Medium | Solid | 1.38 | 0.73 |
| Medium | Checkerboard | 1.85 | 1.39 |
| Large | Solid | 0.49 | 0.47 |
| Large | Checkerboard | 0.50 | 0.47 |

The corners are circles of 38.5 points in the layout and 37 on the screen, at the top and the bottom. Native's bottom corners follow those of the screen. The label stands about 8 points below native's, because the content starts below the strip of the grabber, as in Compose. The black line has one opacity in all directions and turns lighter at the top and the bottom instead. The simulator drew the native pictures.

## Liquid date picker, 2026-12-23

`LiquidDatePicker` takes the rows, the columns, the type and the colors of the calendar above. The day on which its week starts comes from the platform. The twin rendered at 3x with a density of 3. Mean RGB difference over x 30 to 372 by y 290 to 630 points:

| Backdrop | Light | Dark |
| --- | --- | --- |
| Solid | 2.66 | 2.77 |
| Checkerboard | 1.83 | 1.00 |

All of it lies on the edges of the type, the chevrons and the circle. Cranpose lays rows out on whole points and native's weeks stand 44.33 points apart, so a week stands up to two pixels off. The captures show neither today nor the open wheels.

## Color panel, native, 2026-12-24

`testColorPanelLight`, `testColorPanelDark` and `testColorPanelPicks` in `GestureMotionTests.swift` open the panel of SwiftUI's `ColorPicker` on the iOS 27.2 simulator at 3x. The panel floats at 0.96 of its size. These are the numbers before that, from its top left corner.

- A close button 44 points across at 16, 16, the title in the headline style and an eyedropper on the other side. The pages stand at 70 to 102, the grid and the spectrum at 117 to 425, 370 points wide.
- The grid has 12 columns and 10 rows. A frame of 2.8 points marks the picked cell. A drag picks each cell under the finger.
- The spectrum turns the hue from red at the top through yellow, green, cyan, blue and magenta to red. White falls from the left edge to the middle as 1, 0.95, 0.862, 0.745, 0.602, 0.441, 0.274, 0.114, 0 at every eighth. Black rises to the right edge by the same numbers. Between two hues a channel passes 0.096, 0.406 and 0.808 at the quarters. A ring 29.4 points across with a white rim of 3.1 marks the color.
- A slider's track is 34 points tall. Its gradient spans the whole track, the ring keeps inside it. A tap beside the ring changes nothing. The number stands in a white capsule of 76 by 36 points, gray 28 in dark.
- The opacity's track lies over squares of 12 points in the gray 217, the same in both appearances.
- The picked color fills a square of 78 points with corners of 18. The swatches are 30 points across, 48 apart, six in a row. The picked one shows a ring of 2.8 points round a disc of 18.
- "+" adds the color once and moves on by one place.

## Liquid color panel, 2026-12-24

`LiquidColorPickerSheet` draws the grid's 120 colors and the spectrum's stops as measured: three gradients, no shader. A long press on a swatch opens the context menu with Delete. It has no eyedropper, because that reads the pixels of other apps, and no Display P3 codes.
