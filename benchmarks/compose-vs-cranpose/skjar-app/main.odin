// The Skjár subject: the native-canvas scenes and the still wall, which scenes/
// draws through the sk_* procedures here with Skjár's glyph atlas, picture
// stream, clips, retained caches, rotations and instanced quads. This file is a
// modified copy of Skjár's bench/cranpose/main.odin. It adds what linux.py
// reads: the window title PERF_TITLE names, a scale of 1 with SKJAR_SCALE_ONE,
// and perf_data's own `PERF update` line, which FrameIndex writes, as the only
// one.
//
// Copyright (c) 2026 Kieran Hannigan t/a over|yonder tech
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.
package main

import ui "packages:skjar"
import "packages:skjar/gpu"
import "packages:skjar/headless"
import "packages:skjar/platform"
import "base:runtime"
import "core:fmt"
import "core:math"
import "core:os"
import "core:strconv"
import "core:strings"
import x "vendor:x11/xlib"

foreign import scenes "system:scenes"

foreign scenes {
	scene_sizes :: proc(scale, tile_height: ^f32) ---
	open_scene  :: proc() -> rawptr ---
	draw_scene  :: proc(scene: rawptr, w, h, density: f32) -> u32 ---
	close_scene :: proc(scene: rawptr) ---
}

WIDTH :: 1280
HEIGHT :: 820

// A wrapped paragraph's lines are 1.4 em apart with the glyphs centred in
// each, as the Parity rules and the other native-canvas painters set them; a
// single line keeps the height below.
Face :: struct {
	font:                              ui.Font,
	block:                             ui.Paragraph,
	baseline, leading:                 f32,
	paragraph_baseline, paragraph_gap: f32,
}

// The scene calls back synchronously on the main thread, and the Rust side
// owns every string it passes. A wrapped paragraph lives until its text call.
host: runtime.Context
ctx: ui.Context
renderer: gpu.Renderer
faces: [24]Face
sizes: [3][2001]u8
rotations: [4]ui.Rotation
depth: int
caches: [9]ui.Cache
gauntlet: bool

face_at :: #force_inline proc(em: f32, weight: u8) -> ^Face {
	i := sizes[weight][int(100 * em + 0.5)]
	assert(i > 0)
	return &faces[i]
}

// Bakes every face and size the scene asks for into one atlas: Roboto Regular
// and Bold, and the toolkit's mono face for the chat's code.
bake :: proc(root: string, scale, tile, density: f32) -> [dynamic]u8 {
	atlas: ui.Atlas
	defer delete(atlas.mask.values)
	n := 0
	for weight in 0 ..< 3 {
		if weight == 2 && gauntlet do continue
		b := ui.mono_bytes
		if weight < 2 {
			name := weight == 0 ? "Regular" : "Bold"
			path := fmt.tprintf("%s/Roboto-%s.ttf", root, name)
			buf, err := os.read_entire_file(path, context.temp_allocator)
			if err != nil do panic(fmt.tprintf("%s %v", path, err))
			b = buf
		}
		ems := []f32{11, 12, 14, 20, tile * 0.30, tile * 0.26}
		if gauntlet {
			ems = []f32{9 * scale, 10 * scale, 11 * scale, 12 * scale, 11, 9, 13 * scale, 13, 20}
		} else if weight == 2 {
			ems = []f32{11}
		}
		for em, index in ems {
			if gauntlet && (weight == 0 && index >= 6 || weight == 1 && index == 5) do continue
			i := int(100 * em + 0.5)
			if sizes[weight][i] != 0 do continue
			n += 1
			sizes[weight][i] = u8(n)
			f := &faces[n]
			ui.bake_font(&f.font, &atlas, b, em, density, []u64{})
			height := f.font.ascent - f.font.descent
			f.leading = max(1, math.round(height * density)) / density
			if gauntlet && (index == 3 && weight == 0 || index == 6 && weight == 1) {
				f.leading = 1.4 * em
			} else if !gauntlet && em < 10 {
				f.leading = 1.17 * em
			}
			f.baseline = (f.leading - height) * 0.5 + f.font.ascent
			f.paragraph_gap = 1.4 * em
			f.paragraph_baseline = (f.paragraph_gap - height) * 0.5 + f.font.ascent
		}
	}
	return atlas.pixels
}

@(export)
sk_rotate :: proc "c" (x, y, degrees: f32) {
	context = host
	rotations[depth] = ui.begin_rotation(&ctx, x, y, degrees)
	depth += 1
}

@(export)
sk_pop_rotation :: proc "c" () {
	context = host
	depth -= 1
	ui.end_rotation(&ctx, rotations[depth])
}

@(export)
sk_clip :: proc "c" (x, y, w, h: f32) {
	context = host
	headless.push_clip(&ctx.frame, x, y, w, h)
}

@(export)
sk_pop_clip :: proc "c" () {
	context = host
	headless.pop_clip(&ctx.frame)
}

@(export)
sk_rect :: proc "c" (x, y, w, h: f32, ink: u32, alpha: u8, radius: f32) {
	context = host
	ui.push_rect(&ctx, x, y, w, h, ink, radius, alpha = alpha)
}

@(export)
sk_upload :: proc "c" (rgba: [^]u8, y, w, h: int) {
	context = host
	if !gpu.queue_picture(&renderer, rgba[:w * h * 4], 0, y, w, h) do panic("picture upload")
}

@(export)
sk_image :: proc "c" (x, y, w, h: f32, src_y, src_w, src_h: int, radius: f32) {
	context = host
	ui.push_image(&ctx, ui.picture_rect(0, src_y, src_w, src_h), x, y, w, h, radius = radius)
}

@(export)
sk_outline :: proc "c" (x, y, w, h, radius, width: f32, ink: u32) {
	context = host
	ui.push_outline(&ctx, x, y, w, h, width, ink, radius)
}

@(export)
sk_begin_layer :: proc "c" (slot: int, x, y, w, h: f32) -> bool {
	context = host
	return ui.begin_cache(&ctx, &caches[slot], {x, y, w, h})
}

@(export)
sk_end_layer :: proc "c" (slot: int) {
	context = host
	ui.end_cache(&ctx, &caches[slot])
}

@(export)
sk_size :: proc "c" (s: [^]u8, n: int, em: f32, weight: u8, width: f32, result: ^[2]f32) {
	context = host
	f := face_at(em, weight)
	value := string(s[:n])
	if width == 0 {
		result^ = {ui.measure_line(&f.font, value), f.leading}
	} else {
		f.block = ui.wrap(&ctx, value, width, &f.font)
		result^ = {width, f32(f.block.count) * f.paragraph_gap}
	}
}

@(export)
sk_text :: proc "c" (
	x, y, w, h: f32,
	data: [^]u8,
	n: int,
	em: f32,
	weight: u8,
	ink: u32,
	wrap: bool,
) {
	context = host
	f := face_at(em, weight)
	if wrap {
		// The chat measures each message before it paints it. Patchwork's
		// changing paragraph comes with no measure, so it wraps here.
		if !gauntlet do f.block = ui.wrap(&ctx, string(data[:n]), w, &f.font)
		base := y + f.paragraph_baseline
		ui.paragraph(&ctx, x, &base, f.block, ink, f.paragraph_gap, int(h / f.paragraph_gap + 0.5))
		return
	}
	ui.push_line(&ctx, &f.font, x, y + f.baseline, string(data[:n]), ink)
}

@(export)
sk_path :: proc "c" (data: [^][2]f32, n: int, rgb: u32, width, bottom: f32) {
	context = host
	points := data[:n]
	if bottom >= 0 do ui.area(&ctx, points, bottom, rgb)
	ui.polyline(&ctx, points, rgb, width)
}

// Skjár takes its X11 scale from Xft.dpi alone. Every subject draws at a
// scale of 1 (linux.py's SCALE_ONE), so with SKJAR_SCALE_ONE set the window
// goes back to WIDTH x HEIGHT pixels before the first frame is drawn.
scale_one :: proc(win: ^platform.Window) {
	if os.get_env("SKJAR_SCALE_ONE", context.temp_allocator) != "1" || win.scale == platform.SCALE_UNIT do return
	n := &win.native.x11
	if !n.open || n.window == 0 do return
	dpy := x.OpenDisplay(nil)
	if dpy == nil do return
	defer x.CloseDisplay(dpy)
	win.scale = platform.SCALE_UNIT
	win.width, win.height = WIDTH, HEIGHT
	win.native.pixels = {WIDTH, HEIGHT}
	x.ResizeWindow(dpy, x.Window(n.window), WIDTH, HEIGHT)
	x.Flush(dpy)
}

main :: proc() {
	if !run() do os.exit(1)
}

run :: proc() -> bool {
	host = context
	root := os.get_env("PERF_FONTS", context.temp_allocator)
	if root == "" do root = "fonts"
	title := os.get_env("PERF_TITLE", context.temp_allocator)
	if title == "" do title = "Skjár"
	freeze, _ := strconv.parse_int(os.get_env("PERF_FREEZE", context.temp_allocator))
	scale, tile: f32
	scene_sizes(&scale, &tile)
	gauntlet = tile == 0
	defer {for &c in caches do ui.destroy_cache(&c)}
	win: platform.Window
	if err := platform.open_window(
		&win,
		strings.clone_to_cstring(title, context.temp_allocator),
		"perf-compare-skjar",
		WIDTH,
		HEIGHT,
	); err != .None {
		fmt.eprintln(platform.window_error_string(err))
		return false
	}
	defer platform.close_window(&win)
	scale_one(&win)
	ui.init_context(&ctx, nil)
	defer ui.destroy_context(&ctx)
	defer {for &f in faces do ui.destroy_font(&f.font)}
	r := &renderer
	if !ui.configure_renderer(r, &win, bake(root, scale, tile, platform.pixel_scale(&win))) do return false
	defer gpu.destroy_renderer(r)
	scene := open_scene()
	defer close_scene(scene)
	fmt.println(gpu.renderer_device_name(r), gpu.presentation_name(r), win.width, win.height, win.scale)
	input: headless.Input
	for !win.should_close {
		runtime.DEFAULT_TEMP_ALLOCATOR_TEMP_GUARD()
		if win.resized && !ui.configure_renderer(r, &win, nil) do return false
		if win.needs_redraw && win.timing.callback == 0 {
			win.needs_redraw = false
			ui.begin_frame(&ctx, &win, &input, r)
			k := int(draw_scene(scene, ctx.width, ctx.height, ctx.density.x))
			quads, clips := ui.end_frame(&ctx, r)
			if k == 1 || k == freeze do fmt.println("geometry", k, len(quads), len(clips))
			headless.reset_input(&input)
			switch gpu.draw_frame(r, quads, clips) {
			case .Error:
				return false
			case .Presented:
				win.needs_redraw = freeze == 0 || k < freeze
			case .Recreated:
				continue
			case .Minimized:
			}
		}
		if !platform.wait_events(&win, &input) do return false
	}
	return r.validation_errs == 0
}
