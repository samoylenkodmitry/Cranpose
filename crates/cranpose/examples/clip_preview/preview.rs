use std::time::Duration;

use cranpose::prelude::*;

/// A silent clip above a line of its length. A finger on the line moves the picture.
#[composable]
pub fn ClipPreview(uri: String) {
    let player = rememberPlayerWith(|builder| builder.with_audio_role(AudioRole::Muted));
    let progress = rememberProgressStateWithTickInterval(&player, Duration::from_millis(100));
    let clip = player.clone();
    LaunchedEffect(uri.clone(), async move |_| {
        clip.set_media_item(MediaItem::new(uri));
        clip.prepare();
    });

    Column(
        Modifier::empty().fill_max_size(),
        ColumnSpec::default(),
        move || {
            PlayerSurface(
                player.clone(),
                Modifier::empty().fill_max_width().weight(1.0),
                ContentScale::Fit,
            );
            let held = progress.clone();
            Slider(
                Modifier::empty()
                    .fill_max_width()
                    .height(44.0)
                    .content_description("Position"),
                progress.fraction().unwrap_or(0.0),
                move |fraction| held.seek_to_fraction(fraction),
                || {},
                SliderSpec::new().enabled(progress.is_seekable()),
                |line| {
                    Box(
                        Modifier::empty()
                            .offset(line.thumb_offset(), 0.0)
                            .size_points(4.0, 44.0)
                            .background(Color::from_rgb_u8(0x38, 0xBD, 0xF8)),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
        },
    );
}
