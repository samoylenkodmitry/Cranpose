// Browser WebGPU probe exercising two `WgpuRenderer` instances sharing one
// `Arc<wgpu::Device>` with overlapping async submit-validation scopes and
// independent per-renderer error recovery, without monomorphizing a second
// `AppShell<WgpuRenderer>` alongside the web event loop's `AppShell<WebRenderer>`.

use std::{cell::Cell, rc::Rc, sync::Arc};

use cranpose_core::NodeId;
use cranpose_render_common::{
    graph::{CachePolicy, DrawPrimitiveNode, PrimitiveNode},
    scene_store::{Item, OverlayLayer, RecordKind, SceneStore},
    Renderer,
};
use cranpose_render_wgpu::{GpuTarget, WgpuRenderer};
use cranpose_ui_graphics::{
    Brush, Color, CompositingStrategy, DrawPrimitive, GraphicsLayer, Point, Rect, Size,
};
use wasm_bindgen::prelude::*;

const WIDTH: u32 = 160;
const HEIGHT: u32 = 120;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

// Which renderer peer a [`SharedDeviceProbe`] call targets.
#[wasm_bindgen]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ProbePeer {
    // First renderer attached to the shared WebGPU device.
    A = 0,
    // Second renderer attached to the shared WebGPU device.
    B = 1,
}

// Which offscreen-cached card a [`SharedDeviceProbe`] call activates.
#[wasm_bindgen]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ProbeCard {
    // First isolated card slot at `(8, 8)`.
    First = 0,
    // Second isolated card slot at `(76, 8)`.
    Second = 1,
}

// Whether a staged render submits to a valid or destroyed output texture.
#[wasm_bindgen]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ProbeTarget {
    // Submit into the peer's live target texture.
    Valid = 0,
    // Submit into a freshly destroyed texture to inject a validation error.
    Destroyed = 1,
}

#[derive(Clone, Copy)]
struct PeerColors {
    first_inner: Color,
    second_inner: Color,
}

struct Peer {
    renderer: WgpuRenderer,
    colors: PeerColors,
    active: Option<ProbeCard>,
    tick: u32,
    settled: Rc<Cell<u32>>,
    target: wgpu::Texture,
    target_view: wgpu::TextureView,
}

fn rect_primitive(rect: Rect, color: Color) -> PrimitiveNode {
    PrimitiveNode::Draw(Box::new(DrawPrimitiveNode {
        primitive: DrawPrimitive::Rect {
            rect,
            brush: Brush::solid(color),
            stroke: None,
        },
        clip: None,
    }))
}

fn write_peer_scene(
    store: &mut SceneStore,
    active: Option<ProbeCard>,
    tick: u32,
    colors: PeerColors,
) {
    // Clear any attached NodeId on the existing card child so `describe_overlay`
    // updates the layer record in place before reattaching the active card ID.
    if let Some(root) = store.root() {
        if let Some(card_id) = store.items(root).get(1).copied().and_then(Item::as_child) {
            store.set_kind(card_id, RecordKind::Layer, None);
        }
    }
    let bg_r = 0.08 + 0.01 * (tick % 4) as f32;
    let mut layers = vec![OverlayLayer {
        size: Size::new(WIDTH as f32, HEIGHT as f32),
        origin: Point::default(),
        primitives: vec![rect_primitive(
            Rect {
                x: 0.0,
                y: 0.0,
                width: WIDTH as f32,
                height: HEIGHT as f32,
            },
            Color(bg_r, 0.10, 0.14, 1.0),
        )],
    }];
    let card_spec = match active {
        None => None,
        Some(ProbeCard::First) => Some((
            NodeId(9_501),
            8.0,
            Color(0.95, 0.85, 0.15, 1.0),
            colors.first_inner,
        )),
        Some(ProbeCard::Second) => Some((
            NodeId(9_502),
            76.0,
            Color(0.90, 0.35, 0.15, 1.0),
            colors.second_inner,
        )),
    };
    if let Some((_, offset_x, outer, inner)) = card_spec {
        layers.push(OverlayLayer {
            size: Size::new(68.0, 96.0),
            origin: Point {
                x: offset_x,
                y: 8.0,
            },
            primitives: vec![
                rect_primitive(
                    Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 68.0,
                        height: 96.0,
                    },
                    outer,
                ),
                rect_primitive(
                    Rect {
                        x: 10.0,
                        y: 10.0,
                        width: 48.0,
                        height: 76.0,
                    },
                    inner,
                ),
            ],
        });
    }
    store.describe_overlay(Size::new(WIDTH as f32, HEIGHT as f32), &layers);
    if let Some((node_id, _, _, _)) = card_spec {
        if let Some(root) = store.root() {
            if let Some(card_id) = store.items(root).get(1).copied().and_then(Item::as_child) {
                store.set_kind(card_id, RecordKind::Layer, Some(node_id));
                store.set_graphics_layer(
                    card_id,
                    Some(&GraphicsLayer {
                        alpha: 0.85,
                        compositing_strategy: CompositingStrategy::Offscreen,
                        ..GraphicsLayer::default()
                    }),
                );
                store.set_cache_policy(card_id, CachePolicy::Offscreen);
            }
        }
    }
}

impl Peer {
    fn new(
        adapter: &wgpu::Adapter,
        device: &Arc<wgpu::Device>,
        queue: &Arc<wgpu::Queue>,
        colors: PeerColors,
        label: &'static str,
    ) -> Result<Self, JsValue> {
        let mut renderer = WgpuRenderer::new(&[]);
        renderer.init_gpu(GpuTarget::on_adapter(
            adapter,
            Arc::clone(device),
            Arc::clone(queue),
            FORMAT,
        ));
        let settled = Rc::new(Cell::new(0u32));
        let settled_cb = Rc::clone(&settled);
        renderer.set_submit_settled_waker(move || {
            settled_cb.set(settled_cb.get().saturating_add(1));
        });
        let (target, target_view) = create_target(device, label);
        let mut peer = Self {
            renderer,
            colors,
            active: None,
            tick: 0,
            settled,
            target,
            target_view,
        };
        peer.draw_into_valid()?;
        Ok(peer)
    }

    fn describe_current(&mut self) {
        let active = self.active;
        let tick = self.tick;
        let colors = self.colors;
        self.renderer.scene_mut().edit_store(|store| {
            write_peer_scene(store, active, tick, colors);
        });
    }

    fn draw_into_valid(&mut self) -> Result<(), JsValue> {
        self.describe_current();
        self.renderer
            .render(&self.target, &self.target_view, WIDTH, HEIGHT)
            .map_err(|_| JsValue::from_str("valid render failed"))
    }

    fn stage(
        &mut self,
        device: &wgpu::Device,
        card: ProbeCard,
        target: ProbeTarget,
    ) -> Result<(), JsValue> {
        self.active = Some(card);
        match target {
            ProbeTarget::Valid => self.draw_into_valid(),
            ProbeTarget::Destroyed => {
                self.describe_current();
                let (destroyed, destroyed_view) =
                    create_target(device, "SharedDeviceProbe Destroyed Target");
                destroyed.destroy();
                self.renderer
                    .render(&destroyed, &destroyed_view, WIDTH, HEIGHT)
                    .map_err(|_| JsValue::from_str("destroyed render failed"))
            }
        }
    }

    fn repaint(&mut self) -> Result<(), JsValue> {
        self.tick = self.tick.wrapping_add(1);
        self.draw_into_valid()
    }
}

fn create_target(device: &wgpu::Device, label: &'static str) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: WIDTH,
            height: HEIGHT,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

// Hosts two `WgpuRenderer` instances on one WebGPU `wgpu::Device` for browser
// smoke verification of per-renderer submit validation pools.
#[wasm_bindgen]
pub struct SharedDeviceProbe {
    device: Arc<wgpu::Device>,
    peer_a: Peer,
    peer_b: Peer,
}

#[wasm_bindgen]
impl SharedDeviceProbe {
    // Opens one WebGPU device and attaches two `WgpuRenderer` instances to it.
    pub async fn open() -> Result<Self, JsValue> {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::BROWSER_WEBGPU;
        let instance = wgpu::Instance::new(descriptor);
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            })
            .await
            .map_err(|_| JsValue::from_str("request WebGPU adapter failed"))?;
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("SharedDeviceProbe Device"),
                required_limits: adapter.limits(),
                ..Default::default()
            })
            .await
            .map_err(|_| JsValue::from_str("request WebGPU device failed"))?;
        let device = Arc::new(device);
        let queue = Arc::new(queue);
        let peer_a = Peer::new(
            &adapter,
            &device,
            &queue,
            PeerColors {
                first_inner: Color(0.10, 0.90, 0.30, 1.0),
                second_inner: Color(0.92, 0.15, 0.85, 1.0),
            },
            "SharedDeviceProbe Target A",
        )?;
        let peer_b = Peer::new(
            &adapter,
            &device,
            &queue,
            PeerColors {
                first_inner: Color(0.10, 0.80, 0.95, 1.0),
                second_inner: Color(0.95, 0.65, 0.10, 1.0),
            },
            "SharedDeviceProbe Target B",
        )?;
        Ok(Self {
            device,
            peer_a,
            peer_b,
        })
    }

    // Stages `card` on `peer` against a valid or destroyed output texture.
    pub fn stage(
        &mut self,
        peer: ProbePeer,
        card: ProbeCard,
        target: ProbeTarget,
    ) -> Result<(), JsValue> {
        match peer {
            ProbePeer::A => self.peer_a.stage(&self.device, card, target),
            ProbePeer::B => self.peer_b.stage(&self.device, card, target),
        }
    }

    // Repaints `peer` on its valid output texture without changing cards.
    pub fn repaint(&mut self, peer: ProbePeer) -> Result<(), JsValue> {
        match peer {
            ProbePeer::A => self.peer_a.repaint(),
            ProbePeer::B => self.peer_b.repaint(),
        }
    }

    // Settles pending browser submit validations on `peer`.
    pub fn settle(&mut self, peer: ProbePeer) -> bool {
        match peer {
            ProbePeer::A => self.peer_a.renderer.settle_pending_submits(),
            ProbePeer::B => self.peer_b.renderer.settle_pending_submits(),
        }
    }

    // Returns how many times `peer`'s submit-settled callback has fired.
    pub fn settled_count(&self, peer: ProbePeer) -> u32 {
        match peer {
            ProbePeer::A => self.peer_a.settled.get(),
            ProbePeer::B => self.peer_b.settled.get(),
        }
    }
}
