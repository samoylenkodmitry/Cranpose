use std::{
    any::Any,
    cell::Cell,
    hash::{Hash, Hasher},
    rc::Rc,
};

use cranpose_core::NodeId;
use cranpose_foundation::{
    DelegatableNode, DrawModifierNode, ModifierNode, ModifierNodeContext, ModifierNodeElement,
    NodeCapabilities, NodeState,
};

use super::{attach_draw_observer, detach_draw_observer};
use crate::{
    draw::{DrawCommand, DrawCommandFn},
    draw_block::DrawBlock,
    render_state::{DrawObservationScope, observe_draw_reads},
};

// The part of its node's drawing that a block records.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum DrawPhase {
    Behind,
    WithContent,
    Overlay,
}

impl DrawPhase {
    fn command(self, draw: DrawCommandFn) -> DrawCommand {
        match self {
            Self::Behind => DrawCommand::Behind(draw),
            Self::WithContent => DrawCommand::WithContent(draw),
            Self::Overlay => DrawCommand::Overlay(draw),
        }
    }
}

// What a draw modifier draws.
#[derive(Clone)]
enum Draws {
    Block(DrawPhase, Rc<dyn DrawBlock>),
    // The commands of a `draw_with_cache`.
    Cached(Vec<DrawCommand>),
}

impl Draws {
    fn len(&self) -> usize {
        match self {
            Self::Block(..) => 1,
            Self::Cached(commands) => commands.len(),
        }
    }

    // The command at `index`. The state reads of its draw go to `observation`.
    fn command(&self, index: usize, observation: Option<DrawObservationScope>) -> DrawCommand {
        let (phase, block) = match self {
            Self::Block(phase, block) => (*phase, Rc::clone(block)),
            Self::Cached(commands) => return observed(commands[index].clone(), observation),
        };
        phase.command(match observation {
            Some(observation) => Rc::new(move |scope| {
                observe_draw_reads(observation, || block.record(scope));
            }),
            None => Rc::new(move |scope| block.record(scope)),
        })
    }
}

impl PartialEq for Draws {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Block(phase, block), Self::Block(other_phase, other_block)) => {
                phase == other_phase
                    && (Rc::ptr_eq(block, other_block) || block.same_as(&**other_block))
            }
            (Self::Cached(commands), Self::Cached(others)) => {
                commands.len() == others.len()
                    && commands
                        .iter()
                        .zip(others)
                        .all(|(command, other)| command.same_as(other))
            }
            _ => false,
        }
    }
}

fn observed(command: DrawCommand, observation: Option<DrawObservationScope>) -> DrawCommand {
    let Some(observation) = observation else {
        return command;
    };
    let wrap = |draw: DrawCommandFn| -> DrawCommandFn {
        Rc::new(move |scope| observe_draw_reads(observation, || draw(scope)))
    };
    match command {
        DrawCommand::Behind(draw) => DrawCommand::Behind(wrap(draw)),
        DrawCommand::WithContent(draw) => DrawCommand::WithContent(wrap(draw)),
        DrawCommand::Overlay(draw) => DrawCommand::Overlay(wrap(draw)),
        // A background reads no state.
        background @ DrawCommand::Background(_) => background,
    }
}

pub(crate) struct DrawCommandNode {
    draws: Draws,
    node_id: Cell<Option<NodeId>>,
    state: NodeState,
}

impl DrawCommandNode {
    fn new(draws: Draws) -> Self {
        Self {
            draws,
            node_id: Cell::new(None),
            state: NodeState::new(),
        }
    }

    pub(super) fn of_block(phase: DrawPhase, block: Rc<dyn DrawBlock>) -> Self {
        Self::new(Draws::Block(phase, block))
    }

    pub(super) fn set_block(&mut self, phase: DrawPhase, block: Rc<dyn DrawBlock>) {
        self.draws = Draws::Block(phase, block);
    }

    pub(crate) fn observed_commands(
        &self,
        modifier_index: usize,
    ) -> impl Iterator<Item = DrawCommand> + '_ {
        let node_id = self.node_id.get();
        (0..self.draws.len()).map(move |index| {
            let observation =
                node_id.map(|node_id| DrawObservationScope::new(node_id, modifier_index, index));
            self.draws.command(index, observation)
        })
    }
}

impl DelegatableNode for DrawCommandNode {
    fn node_state(&self) -> &NodeState {
        &self.state
    }
}

impl ModifierNode for DrawCommandNode {
    fn on_attach(&mut self, context: &mut dyn ModifierNodeContext) {
        attach_draw_observer(&self.node_id, context);
    }

    fn on_detach(&mut self) {
        detach_draw_observer(&self.node_id);
    }

    fn as_draw_node(&self) -> Option<&dyn DrawModifierNode> {
        Some(self)
    }

    fn as_draw_node_mut(&mut self) -> Option<&mut dyn DrawModifierNode> {
        Some(self)
    }
}

impl DrawModifierNode for DrawCommandNode {}

#[derive(Clone, PartialEq)]
pub(crate) struct DrawCommandElement {
    draws: Draws,
}

impl DrawCommandElement {
    pub(crate) fn new(phase: DrawPhase, block: impl DrawBlock) -> Self {
        Self {
            draws: Draws::Block(phase, Rc::new(block)),
        }
    }

    pub(crate) fn from_commands(commands: Vec<DrawCommand>) -> Self {
        Self {
            draws: Draws::Cached(commands),
        }
    }
}

impl std::fmt::Debug for DrawCommandElement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DrawCommandElement")
            .field("commands", &self.draws.len())
            .finish()
    }
}

impl Eq for DrawCommandElement {}

impl Hash for DrawCommandElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        match &self.draws {
            Draws::Block(phase, block) => {
                phase.hash(state);
                (&**block as &dyn Any).type_id().hash(state);
            }
            Draws::Cached(commands) => commands.len().hash(state),
        }
    }
}

impl ModifierNodeElement for DrawCommandElement {
    type Node = DrawCommandNode;

    fn create(&self) -> Self::Node {
        DrawCommandNode::new(self.draws.clone())
    }

    fn update(&self, node: &mut Self::Node) {
        node.draws = self.draws.clone();
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::DRAW
    }
}
