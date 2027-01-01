use std::{
    collections::VecDeque,
    rc::Rc,
    sync::{Mutex, PoisonError},
};

use cranpose_app_shell::AppShell;
use cranpose_render_wgpu::WgpuRenderer;
use cranpose_services::DragAndDropServiceEvent;
use cranpose_ui::{DragAndDropPayload, Point};

const MAX_PENDING_SHELL_EVENTS: usize = 32;

static SHELL_QUEUE: Mutex<VecDeque<DragAndDropServiceEvent>> = Mutex::new(VecDeque::new());

pub(crate) fn push(event: DragAndDropServiceEvent) {
    let mut queue = SHELL_QUEUE.lock().unwrap_or_else(PoisonError::into_inner);
    while queue.len() >= MAX_PENDING_SHELL_EVENTS {
        queue.pop_front();
    }
    queue.push_back(event);
}

pub(crate) fn drain_into_shell(shell: &mut AppShell<WgpuRenderer>) {
    let events = {
        let mut queue = SHELL_QUEUE.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut *queue)
    };
    for event in events {
        match event {
            DragAndDropServiceEvent::Entered(hover) | DragAndDropServiceEvent::Moved(hover) => {
                let local = hover.position.map(|p| Point { x: p.x, y: p.y });
                shell.primary().external_drag_hover(Rc::new(hover), local);
            }
            DragAndDropServiceEvent::Exited => {
                shell.primary().external_drag_exit();
            }
            DragAndDropServiceEvent::Dropped(data) => {
                let local = data.position.map(|p| Point { x: p.x, y: p.y });
                let payload: DragAndDropPayload = Rc::new(data);
                shell.primary().external_drag_drop(&payload, local);
            }
            DragAndDropServiceEvent::OutgoingFinished(_) => {}
        }
    }
}
