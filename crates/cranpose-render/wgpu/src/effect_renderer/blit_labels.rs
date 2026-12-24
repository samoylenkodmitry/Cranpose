// Fixed pipeline labels for effect blit and projective-blit variants.

pub(super) const BLIT_LABELS: [[&str; 4]; 3] = [
    [
        "effect/blit-src-over",
        "effect/blit-src-over-nearest-unmasked",
        "effect/blit-src-over-depth",
        "effect/blit-src-over-nearest-unmasked-depth",
    ],
    [
        "effect/blit-src",
        "effect/blit-src-nearest-unmasked",
        "effect/blit-src-depth",
        "effect/blit-src-nearest-unmasked-depth",
    ],
    [
        "effect/blit-dst-out",
        "effect/blit-dst-out-nearest-unmasked",
        "effect/blit-dst-out-depth",
        "effect/blit-dst-out-nearest-unmasked-depth",
    ],
];

pub(super) const PROJECTIVE_LABELS: [[&str; 8]; 3] = [
    [
        "effect/projective-src-over",
        "effect/projective-src-over-texels",
        "effect/projective-src-over-depth",
        "effect/projective-src-over-texels-depth",
        "effect/projective-src-over-rounded",
        "effect/projective-src-over-texels-rounded",
        "effect/projective-src-over-rounded-depth",
        "effect/projective-src-over-texels-rounded-depth",
    ],
    [
        "effect/projective-src",
        "effect/projective-src-texels",
        "effect/projective-src-depth",
        "effect/projective-src-texels-depth",
        "effect/projective-src-rounded",
        "effect/projective-src-texels-rounded",
        "effect/projective-src-rounded-depth",
        "effect/projective-src-texels-rounded-depth",
    ],
    [
        "effect/projective-dst-out",
        "effect/projective-dst-out-texels",
        "effect/projective-dst-out-depth",
        "effect/projective-dst-out-texels-depth",
        "effect/projective-dst-out-rounded",
        "effect/projective-dst-out-texels-rounded",
        "effect/projective-dst-out-rounded-depth",
        "effect/projective-dst-out-texels-rounded-depth",
    ],
];
