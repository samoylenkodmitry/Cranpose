use std::sync::Arc;

use super::{
    SceneWarmUp, request_scene_warm_ups, request_shader_warm_ups, scene_warm_ups_after,
    shader_warm_ups_after,
};
use crate::{
    RuntimeShader,
    space::{Light, Multisample, Vec3},
};

fn warm_up(tag: &str) -> RuntimeShader {
    RuntimeShader::new(&format!("// shader_warm_up_tests {tag}"))
}

fn position(requests: &[RuntimeShader], warm_up: &RuntimeShader) -> Option<usize> {
    requests.iter().position(|requested| requested == warm_up)
}

#[test]
fn requests_are_kept_once_each_in_request_order() {
    let first = warm_up("order-first");
    let second = warm_up("order-second");
    request_shader_warm_ups([first.clone(), second.clone(), first.clone()]);
    request_shader_warm_ups([second.clone()]);

    let requests = shader_warm_ups_after(0);
    assert_eq!(
        requests
            .iter()
            .filter(|requested| **requested == first)
            .count(),
        1,
        "a warm-up requested twice compiles once"
    );
    assert_eq!(
        requests
            .iter()
            .filter(|requested| **requested == second)
            .count(),
        1
    );
    assert!(position(&requests, &first) < position(&requests, &second));
}

#[test]
fn a_renderer_reads_only_the_requests_it_has_not_queued() {
    let early = warm_up("after-early");
    request_shader_warm_ups([early.clone()]);
    let seen = shader_warm_ups_after(0).len();
    let late = warm_up("after-late");
    request_shader_warm_ups([late.clone()]);

    let fresh = shader_warm_ups_after(seen);
    assert!(position(&fresh, &late).is_some());
    assert!(
        position(&fresh, &early).is_none(),
        "a request already queued is not handed out again"
    );
    let everything = shader_warm_ups_after(0).len();
    assert!(shader_warm_ups_after(everything).is_empty());
}

#[test]
fn scene_warm_up_requests_are_deduplicated_and_read_by_cursor() {
    let soft = Some(Light {
        direction: Vec3::new(0.4, 0.5, 0.7),
        ambient: 0.5,
        shadows: true,
        size: 0.45,
    });
    let stage = SceneWarmUp::Stage {
        light: soft,
        multisample: Multisample::X4,
    };
    let shader: Arc<str> = Arc::from("// scene_warm_up_tests shader");
    let shaded = SceneWarmUp::Shaded {
        shader: Arc::clone(&shader),
        light: soft,
        multisample: Multisample::X4,
        solid: true,
    };
    let volume = SceneWarmUp::Volume {
        shader: Arc::from("// scene_warm_up_tests volume"),
        multisample: Multisample::X4,
    };
    let before = scene_warm_ups_after(0).len();
    request_scene_warm_ups([stage.clone(), shaded.clone(), stage.clone()]);
    request_scene_warm_ups([shaded.clone()]);
    let first_batch = scene_warm_ups_after(before);
    assert!(first_batch.contains(&stage));
    assert!(first_batch.contains(&shaded));
    assert_eq!(first_batch.iter().filter(|r| **r == shaded).count(), 1);

    let after_first = scene_warm_ups_after(0).len();
    request_scene_warm_ups([volume.clone()]);
    let second_batch = scene_warm_ups_after(after_first);
    assert!(second_batch.contains(&volume));
    assert!(!second_batch.contains(&shaded));
    assert!(scene_warm_ups_after(scene_warm_ups_after(0).len()).is_empty());
}
