use std::time::Duration;

use cranpose_app_shell::AppShell;
use cranpose_render_pixels::PixelsRenderer;
use cranpose_testing::robot_assertions::find_semantics_node as find;
use cranpose_ui::SemanticsRole;
use perf_compare::{ChatSource, PatchworkLoad, PatchworkScreen};
use perf_data::{CHAT_TOKENS_PER_FRAME, ChatToken, chat_status};

const FRAME: Duration = Duration::from_nanos(16_666_667);

// The patchwork with the chat source of `--chat=NAME`.
fn patchwork(chat: &str) -> AppShell<PixelsRenderer> {
    let chat = ChatSource::from_name(chat);
    let mut shell = AppShell::new_with_size(
        PixelsRenderer::new(),
        cranpose_core::location_key(file!(), line!(), column!()),
        move || {
            PatchworkScreen(PatchworkLoad {
                tier: 1,
                freeze: 0,
                chat,
            })
        },
        (1280, 820),
        (1280.0, 820.0),
    );
    shell.set_semantics_enabled(true);
    // The first update composes the screen and starts its frame loop.
    shell.update();
    shell
}

// The chat's status line, which ends with its token count.
fn status(shell: &mut AppShell<PixelsRenderer>) -> String {
    let tree = shell.semantics_tree().expect("patchwork semantics");
    let node = find(tree.root(), &|node| {
        matches!(&node.role, SemanticsRole::Text { value } if value.as_str().ends_with(" tokens)"))
    })
    .expect("the chat shows its status");
    match &node.role {
        SemanticsRole::Text { value } => value.as_str().to_owned(),
        _ => unreachable!("the status is text"),
    }
}

#[test]
fn inline_chat_shows_the_same_tokens_on_every_run() {
    let mut shell = patchwork("inline");
    for frames in 1..=30 {
        shell.update_after_exact_interval(FRAME);
        assert_eq!(
            status(&mut shell),
            chat_status(ChatToken::after(frames * CHAT_TOKENS_PER_FRAME)),
            "after {frames} frames"
        );
    }
}
