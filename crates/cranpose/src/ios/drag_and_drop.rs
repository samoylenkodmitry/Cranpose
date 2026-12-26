#![expect(
    unsafe_code,
    reason = "Objective-C UIDropInteractionDelegate for UIKit"
)]

use std::{
    cell::Cell,
    sync::{Arc, Mutex, PoisonError},
};

use block2::RcBlock;
use cranpose_services::{
    DragAndDropBackend, DragAndDropCapabilities, DragAndDropServiceEvent, DragDataKind, DragHover,
    DragOperation, DragPosition, DroppedData, IncomingContent, publish_drag_and_drop_event,
    publish_incoming_content, set_platform_drag_and_drop,
};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained,
    runtime::ProtocolObject,
};
use objc2_foundation::{NSData, NSError, NSObject, NSObjectProtocol, NSString};
use objc2_ui_kit::{
    UIDragDropSession, UIDropInteraction, UIDropInteractionDelegate, UIDropOperation,
    UIDropProposal, UIDropSession, UIInteraction,
};
use winit::{event_loop::EventLoopProxy, window::Window};

struct IosDragAndDrop;

impl DragAndDropBackend for IosDragAndDrop {
    fn capabilities(&self) -> DragAndDropCapabilities {
        DragAndDropCapabilities {
            can_receive_drop: true,
            can_start_drag: false,
            reports_hover_position: true,
        }
    }
}

struct DropDelegateIvars {
    proxy: EventLoopProxy,
    hovering: Cell<bool>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CranposeDropDelegate"]
    #[ivars = DropDelegateIvars]
    struct DropDelegate;

    unsafe impl NSObjectProtocol for DropDelegate {}

    unsafe impl UIDropInteractionDelegate for DropDelegate {
        #[unsafe(method(dropInteraction:canHandleSession:))]
        fn can_handle_session(
            &self,
            _interaction: &UIDropInteraction,
            session: &ProtocolObject<dyn UIDropSession>,
        ) -> bool {
            !session.items().is_empty()
        }

        #[unsafe(method(dropInteraction:sessionDidEnter:))]
        fn session_did_enter(
            &self,
            interaction: &UIDropInteraction,
            session: &ProtocolObject<dyn UIDropSession>,
        ) {
            self.ivars().hovering.set(true);
            let hover = hover_from_session(interaction, session);
            emit_event(&self.ivars().proxy, DragAndDropServiceEvent::Entered(hover));
        }

        #[unsafe(method_id(dropInteraction:sessionDidUpdate:))]
        fn session_did_update(
            &self,
            interaction: &UIDropInteraction,
            session: &ProtocolObject<dyn UIDropSession>,
        ) -> Retained<UIDropProposal> {
            self.ivars().hovering.set(true);
            let hover = hover_from_session(interaction, session);
            emit_event(&self.ivars().proxy, DragAndDropServiceEvent::Moved(hover));
            UIDropProposal::initWithDropOperation(
                UIDropProposal::alloc(MainThreadMarker::from(self)),
                UIDropOperation::Copy,
            )
        }

        #[unsafe(method(dropInteraction:sessionDidExit:))]
        fn session_did_exit(
            &self,
            _interaction: &UIDropInteraction,
            _session: &ProtocolObject<dyn UIDropSession>,
        ) {
            self.finish_hover();
        }

        #[unsafe(method(dropInteraction:sessionDidEnd:))]
        fn session_did_end(
            &self,
            _interaction: &UIDropInteraction,
            _session: &ProtocolObject<dyn UIDropSession>,
        ) {
            self.finish_hover();
        }

        #[unsafe(method(dropInteraction:performDrop:))]
        fn perform_drop(
            &self,
            interaction: &UIDropInteraction,
            session: &ProtocolObject<dyn UIDropSession>,
        ) {
            self.ivars().hovering.set(false);
            let position = session_position(interaction, session);
            let items = session.items();
            let count = items.len();
            if count == 0 {
                emit_event(&self.ivars().proxy, DragAndDropServiceEvent::Exited);
                return;
            }
            let batch = Arc::new(Mutex::new(PendingIosDrop {
                remaining: count,
                position,
                items: Vec::new(),
                text: None,
                html: None,
                uris: Vec::new(),
            }));
            for item in items {
                let provider = item.itemProvider();
                let utis = provider.registeredTypeIdentifiers();
                let suggested = provider.suggestedName().map(|name| name.to_string());
                let Some((chosen_uti, load_kind)) = pick_uti(&utis) else {
                    finish_one_item(&batch, &self.ivars().proxy);
                    continue;
                };
                let uti_ns = NSString::from_str(&chosen_uti);
                let batch_clone = Arc::clone(&batch);
                let proxy = self.ivars().proxy.clone();
                let handler = RcBlock::new(move |data: *mut NSData, _error: *mut NSError| {
                    if !data.is_null() {
                        // SAFETY: UIKit hands a valid `NSData` pointer to the completion block for its duration.
                        let bytes = unsafe { (&*data).to_vec() };
                        if !bytes.is_empty() {
                            let mut guard =
                                batch_clone.lock().unwrap_or_else(PoisonError::into_inner);
                            match load_kind {
                                IosLoadKind::PlainText => {
                                    if let Ok(text) = String::from_utf8(bytes)
                                        && !text.is_empty()
                                    {
                                        match guard.text.as_mut() {
                                            Some(existing) => {
                                                existing.push('\n');
                                                existing.push_str(&text);
                                            }
                                            None => guard.text = Some(text),
                                        }
                                    }
                                }
                                IosLoadKind::Html => {
                                    if let Ok(html) = String::from_utf8(bytes)
                                        && !html.is_empty()
                                    {
                                        guard.html = Some(html);
                                    }
                                }
                                IosLoadKind::Url => {
                                    if let Ok(url) = String::from_utf8(bytes) {
                                        let trimmed = url.trim();
                                        if !trimmed.is_empty() {
                                            guard.uris.push(trimmed.to_owned());
                                        }
                                    }
                                }
                                IosLoadKind::Binary { mime, fallback_ext } => {
                                    let name = suggested
                                        .clone()
                                        .unwrap_or_else(|| format!("dropped.{fallback_ext}"));
                                    let content = IncomingContent::from_bytes(bytes)
                                        .with_name(name)
                                        .with_mime_type(mime);
                                    guard.items.push(content);
                                }
                            }
                        }
                    }
                    finish_one_item(&batch_clone, &proxy);
                });
                // SAFETY: `handler` is a sendable `RcBlock` whose captured state is `Send + Sync`.
                let _progress = unsafe {
                    provider.loadDataRepresentationForTypeIdentifier_completionHandler(
                        &uti_ns, &handler,
                    )
                };
            }
        }
    }
);

impl DropDelegate {
    fn new(mtm: MainThreadMarker, proxy: EventLoopProxy) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(DropDelegateIvars {
            proxy,
            hovering: Cell::new(false),
        });
        // SAFETY: `NSObject`'s designated initializer on an allocated `DropDelegate`.
        unsafe { msg_send![super(this), init] }
    }

    fn finish_hover(&self) {
        if self.ivars().hovering.replace(false) {
            emit_event(&self.ivars().proxy, DragAndDropServiceEvent::Exited);
        }
    }
}

pub(crate) struct IosDropRegistration {
    _delegate: Retained<DropDelegate>,
    _interaction: Retained<UIDropInteraction>,
}

pub(crate) fn register(window: &dyn Window, event_proxy: EventLoopProxy) {
    set_platform_drag_and_drop(Arc::new(IosDragAndDrop));
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Some(root_view) = super::scene::winit_view(window) else {
        log::warn!("iOS drag and drop is off: the window has no UIKit view");
        return;
    };
    let delegate = DropDelegate::new(mtm, event_proxy);
    let interaction = UIDropInteraction::initWithDelegate(
        UIDropInteraction::alloc(mtm),
        ProtocolObject::from_ref(&*delegate),
    );
    root_view.addInteraction(ProtocolObject::from_ref(&*interaction));
    crate::thread_state::with(|state| {
        *state.ios.drop_registration.borrow_mut() = Some(IosDropRegistration {
            _delegate: delegate,
            _interaction: interaction,
        });
    });
}

struct PendingIosDrop {
    remaining: usize,
    position: Option<DragPosition>,
    items: Vec<IncomingContent>,
    text: Option<String>,
    html: Option<String>,
    uris: Vec<String>,
}

fn finish_one_item(batch: &Arc<Mutex<PendingIosDrop>>, proxy: &EventLoopProxy) {
    let completed = {
        let mut guard = batch.lock().unwrap_or_else(PoisonError::into_inner);
        guard.remaining = guard.remaining.saturating_sub(1);
        if guard.remaining == 0 {
            Some(DroppedData {
                position: guard.position,
                items: std::mem::take(&mut guard.items),
                text: guard.text.take(),
                html: guard.html.take(),
                uris: std::mem::take(&mut guard.uris),
                operation: DragOperation::Copy,
            })
        } else {
            None
        }
    };
    let Some(dropped) = completed else {
        return;
    };
    if dropped.is_empty() {
        emit_event(proxy, DragAndDropServiceEvent::Exited);
    } else {
        for item in &dropped.items {
            publish_incoming_content(item.clone());
        }
        emit_event(proxy, DragAndDropServiceEvent::Dropped(dropped));
    }
}

fn emit_event(proxy: &EventLoopProxy, event: DragAndDropServiceEvent) {
    crate::external_drag_queue::push(event.clone());
    publish_drag_and_drop_event(event);
    proxy.wake_up();
}

fn session_position(
    interaction: &UIDropInteraction,
    session: &ProtocolObject<dyn UIDropSession>,
) -> Option<DragPosition> {
    let view = interaction.view()?;
    let pt = session.locationInView(&view);
    Some(DragPosition::new(pt.x as f32, pt.y as f32))
}

fn hover_from_session(
    interaction: &UIDropInteraction,
    session: &ProtocolObject<dyn UIDropSession>,
) -> DragHover {
    let mut kinds = Vec::new();
    for item in session.items() {
        for uti in item.itemProvider().registeredTypeIdentifiers() {
            let s = uti.to_string();
            let kind = classify_uti(&s);
            if !kinds.contains(&kind) {
                kinds.push(kind);
            }
        }
    }
    DragHover::new(kinds)
        .with_position(session_position(interaction, session))
        .with_operation(DragOperation::Copy)
}

fn classify_uti(uti: &str) -> DragDataKind {
    match uti {
        "public.plain-text" | "public.utf8-plain-text" | "public.text" => DragDataKind::PlainText,
        "public.html" => DragDataKind::Html,
        "public.url" => DragDataKind::Uri,
        other
            if other.starts_with("public.png")
                || other.starts_with("public.jpeg")
                || other.starts_with("public.heic")
                || other == "public.image"
                || other == "com.compuserve.gif"
                || other == "org.webmproject.webp" =>
        {
            DragDataKind::Image
        }
        _ => DragDataKind::Files,
    }
}

#[derive(Clone, Copy)]
enum IosLoadKind {
    PlainText,
    Html,
    Url,
    Binary {
        mime: &'static str,
        fallback_ext: &'static str,
    },
}

fn pick_uti(utis: &objc2_foundation::NSArray<NSString>) -> Option<(String, IosLoadKind)> {
    let list: Vec<String> = utis.iter().map(|s| s.to_string()).collect();
    for &(uti, mime, ext) in &[
        ("public.png", "image/png", "png"),
        ("public.jpeg", "image/jpeg", "jpg"),
        ("public.heic", "image/heic", "heic"),
        ("com.compuserve.gif", "image/gif", "gif"),
        ("org.webmproject.webp", "image/webp", "webp"),
        ("com.adobe.pdf", "application/pdf", "pdf"),
    ] {
        if list.iter().any(|candidate| candidate == uti) {
            return Some((
                uti.to_owned(),
                IosLoadKind::Binary {
                    mime,
                    fallback_ext: ext,
                },
            ));
        }
    }
    for candidate in &list {
        if candidate == "public.utf8-plain-text" || candidate == "public.plain-text" {
            return Some((candidate.clone(), IosLoadKind::PlainText));
        }
    }
    for candidate in &list {
        if candidate == "public.url" {
            return Some((candidate.clone(), IosLoadKind::Url));
        }
    }
    for candidate in &list {
        if candidate == "public.html" {
            return Some((candidate.clone(), IosLoadKind::Html));
        }
    }
    list.into_iter().next().map(|uti| {
        (
            uti,
            IosLoadKind::Binary {
                mime: "application/octet-stream",
                fallback_ext: "bin",
            },
        )
    })
}
