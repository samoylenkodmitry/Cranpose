use cranpose_animation::AnimationType;
use cranpose_ui::{
    ContentTransform, EnterTransition, ExitTransition, SlideDirection, fade_in, fade_out,
    slide_into_container, slide_out_of_container,
};

/// How a [`NavHost`](crate::NavHostWithTransitions) changes its screens, with
/// the names of Compose's `NavHost` parameters.
#[derive(Clone, Debug, PartialEq)]
pub struct NavTransitions {
    /// Brings in the screen that is navigated to.
    pub enter: EnterTransition,
    /// Takes away the screen that is navigated from.
    pub exit: ExitTransition,
    /// Brings back the screen beneath the one that is popped.
    pub pop_enter: EnterTransition,
    /// Takes away the screen that is popped.
    pub pop_exit: ExitTransition,
}

impl NavTransitions {
    /// Fades between screens both ways.
    pub fn fade(animation: AnimationType) -> Self {
        let enter = fade_in().with_animation(animation);
        let exit = fade_out().with_animation(animation);
        Self {
            enter: enter.clone(),
            exit: exit.clone(),
            pop_enter: enter,
            pop_exit: exit,
        }
    }

    /// Slides a new screen in from the end edge and pushes the screen beneath
    /// out at the start edge. A pop slides both the other way, and so does a
    /// back gesture under the finger.
    pub fn slide(animation: AnimationType) -> Self {
        let enter = |towards| slide_into_container(towards).with_animation(animation);
        let exit = |towards| slide_out_of_container(towards).with_animation(animation);
        Self {
            enter: enter(SlideDirection::Start),
            exit: exit(SlideDirection::Start),
            pop_enter: enter(SlideDirection::End),
            pop_exit: exit(SlideDirection::End),
        }
    }

    pub(crate) fn push(&self) -> ContentTransform {
        self.enter.clone().together_with(self.exit.clone())
    }

    pub(crate) fn pop(&self) -> ContentTransform {
        self.pop_enter.clone().together_with(self.pop_exit.clone())
    }
}
