// Browser WebGPU probe exercising two `WgpuRenderer` instances sharing one
// `Arc<wgpu::Device>` with overlapping async submit-validation scopes and
// independent per-renderer error recovery.
#![cfg(target_arch = "wasm32")]

mod webgl_buffer_writes;
mod webgl_errors;

use std::{
    cell::Cell,
    future::Future,
    pin::Pin,
    rc::Rc,
    sync::{Arc, Mutex, PoisonError},
    task::{Context, Poll, Waker},
};

use cranpose_core::NodeId;
use cranpose_render_common::{
    Renderer,
    graph::{
        CachePolicy, DrawPrimitiveNode, IsolationReasons, LayerNode, PrimitiveEntry, PrimitiveNode,
        PrimitivePhase, ProjectiveTransform, RenderNode,
    },
};
use cranpose_render_wgpu::{
    CancelReason, GpuTarget, PresentOutcome, WgpuRenderer, WgpuRendererError,
};
use cranpose_ui_graphics::{
    Brush, Color, CompositingStrategy, DrawPrimitive, GraphicsLayer, Point, Rect, Size,
};
use wasm_bindgen::prelude::*;

const WIDTH: u32 = 160;
const HEIGHT: u32 = 120;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

// Which renderer peer a probe call targets.
#[wasm_bindgen]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ProbePeer {
    A = 0,
    B = 1,
}

// Which offscreen-cached card a probe call activates.
#[wasm_bindgen]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ProbeCard {
    First = 0,
    Second = 1,
}

// Whether a staged render submits to a valid or destroyed output texture.
#[wasm_bindgen]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ProbeTarget {
    Valid = 0,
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
    tick: u8,
    settled: Rc<Cell<u32>>,
    target: wgpu::Texture,
    target_view: wgpu::TextureView,
}

fn solid_rect(rect: Rect, color: Color) -> RenderNode {
    RenderNode::Primitive(PrimitiveEntry {
        phase: PrimitivePhase::BeforeChildren,
        node: PrimitiveNode::Draw(Box::new(DrawPrimitiveNode {
            primitive: DrawPrimitive::Rect {
                rect,
                brush: Brush::solid(color),
                stroke: None,
            },
            clip: None,
        })),
    })
}

fn peer_graph(active: Option<ProbeCard>, tick: u8, colors: PeerColors) -> LayerNode {
    let width = 160.0;
    let height = 120.0;
    let bg_r = 0.08 + 0.01 * f32::from(tick & 3);
    let mut children = vec![solid_rect(
        Rect {
            x: 0.0,
            y: 0.0,
            width,
            height,
        },
        Color(bg_r, 0.10, 0.14, 1.0),
    )];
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
    if let Some((node_id, offset_x, outer, inner)) = card_spec {
        children.push(RenderNode::Layer(Box::new(LayerNode {
            node_id: Some(node_id),
            size: Size::new(68.0, 96.0),
            transform_to_parent: ProjectiveTransform::translation(offset_x, 8.0),
            origin_in_parent: Point {
                x: offset_x,
                y: 8.0,
            },
            graphics_layer: GraphicsLayer {
                alpha: 0.85,
                compositing_strategy: CompositingStrategy::Offscreen,
                ..GraphicsLayer::default()
            }
            .into(),
            isolation: IsolationReasons {
                explicit_offscreen: true,
                group_opacity: true,
                ..IsolationReasons::default()
            },
            cache_policy: CachePolicy::Offscreen,
            children: vec![
                solid_rect(
                    Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 68.0,
                        height: 96.0,
                    },
                    outer,
                ),
                solid_rect(
                    Rect {
                        x: 10.0,
                        y: 10.0,
                        width: 48.0,
                        height: 76.0,
                    },
                    inner,
                ),
            ],
            ..LayerNode::default()
        })));
    }
    LayerNode {
        size: Size::new(width, height),
        children,
        ..LayerNode::default()
    }
}

const MAX_UPLOAD_RETRIES: usize = 64;

struct QueueDone {
    state: Arc<Mutex<(bool, Option<Waker>)>>,
}

impl Future for QueueDone {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.0 {
            Poll::Ready(())
        } else {
            guard.1 = Some(cx.waker().clone());
            Poll::Pending
        }
    }
}

fn wait_for_queue(queue: &wgpu::Queue) -> QueueDone {
    let state = Arc::new(Mutex::new((false, None::<Waker>)));
    let signal = Arc::clone(&state);
    queue.on_submitted_work_done(move || {
        let waker = {
            let mut guard = signal.lock().unwrap_or_else(PoisonError::into_inner);
            guard.0 = true;
            guard.1.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    });
    QueueDone { state }
}

async fn draw_settled(
    renderer: &mut WgpuRenderer,
    queue: &wgpu::Queue,
    label: &str,
    mut draw: impl FnMut(&mut WgpuRenderer) -> Result<PresentOutcome, WgpuRendererError>,
) -> Result<(), JsValue> {
    for _ in 0..MAX_UPLOAD_RETRIES {
        match draw(renderer) {
            Ok(PresentOutcome::Presented | PresentOutcome::Unchanged) => return Ok(()),
            Ok(PresentOutcome::Cancelled(CancelReason::UploadsBehind)) => {
                wait_for_queue(queue).await;
            }
            Ok(other) => {
                return Err(JsValue::from_str(&format!(
                    "{label}: frame ended {other:?}"
                )));
            }
            Err(_) => return Err(JsValue::from_str(&format!("{label} failed"))),
        }
    }
    Err(JsValue::from_str(&format!(
        "{label}: uploads stayed behind GPU after {MAX_UPLOAD_RETRIES} retries"
    )))
}

impl Peer {
    async fn new(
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
        peer.draw_into_valid(queue).await?;
        Ok(peer)
    }

    fn describe_current(&mut self) {
        let graph = peer_graph(self.active, self.tick, self.colors);
        self.renderer.scene_mut().describe(&graph);
    }

    async fn draw_into_valid(&mut self, queue: &wgpu::Queue) -> Result<(), JsValue> {
        self.describe_current();
        draw_settled(&mut self.renderer, queue, "valid render", |renderer| {
            renderer.render(&self.target, &self.target_view, WIDTH, HEIGHT)
        })
        .await
    }

    async fn stage(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        card: ProbeCard,
        target: ProbeTarget,
    ) -> Result<(), JsValue> {
        self.active = Some(card);
        match target {
            ProbeTarget::Valid => self.draw_into_valid(queue).await,
            ProbeTarget::Destroyed => {
                self.describe_current();
                let (destroyed, destroyed_view) =
                    create_target(device, "SharedDeviceProbe Destroyed Target");
                destroyed.destroy();
                draw_settled(&mut self.renderer, queue, "destroyed render", |renderer| {
                    renderer.render(&destroyed, &destroyed_view, WIDTH, HEIGHT)
                })
                .await
            }
        }
    }

    async fn repaint(&mut self, queue: &wgpu::Queue) -> Result<(), JsValue> {
        self.tick = self.tick.wrapping_add(1);
        self.draw_into_valid(queue).await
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
        texture_binding_view_dimension: None,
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

// Hosts two `WgpuRenderer` instances on one WebGPU `wgpu::Device`.
#[wasm_bindgen]
pub struct SharedDeviceProbe {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    peer_a: Peer,
    peer_b: Peer,
}

#[wasm_bindgen]
impl SharedDeviceProbe {
    // Opens one WebGPU device and attaches two `WgpuRenderer` instances to it.
    pub async fn open() -> Result<Self, JsValue> {
        console_error_panic_hook::set_once();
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
        )
        .await?;
        let peer_b = Peer::new(
            &adapter,
            &device,
            &queue,
            PeerColors {
                first_inner: Color(0.10, 0.80, 0.95, 1.0),
                second_inner: Color(0.95, 0.65, 0.10, 1.0),
            },
            "SharedDeviceProbe Target B",
        )
        .await?;
        Ok(Self {
            device,
            queue,
            peer_a,
            peer_b,
        })
    }

    // Stages `card` on `peer` against a valid or destroyed output texture.
    pub async fn stage(
        &mut self,
        peer: ProbePeer,
        card: ProbeCard,
        target: ProbeTarget,
    ) -> Result<(), JsValue> {
        match peer {
            ProbePeer::A => {
                self.peer_a
                    .stage(&self.device, &self.queue, card, target)
                    .await
            }
            ProbePeer::B => {
                self.peer_b
                    .stage(&self.device, &self.queue, card, target)
                    .await
            }
        }
    }

    // Repaints `peer` on its valid output texture without changing cards.
    pub async fn repaint(&mut self, peer: ProbePeer) -> Result<(), JsValue> {
        match peer {
            ProbePeer::A => self.peer_a.repaint(&self.queue).await,
            ProbePeer::B => self.peer_b.repaint(&self.queue).await,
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
