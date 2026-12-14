#[derive(Clone, Copy, Debug)]
pub(crate) enum EasingKind {
    Linear,
    Ease,
    EaseIn,
    EaseOut,
    EaseInOut,
    FastOutSlowIn,
}

impl EasingKind {
    pub(crate) fn parse(name: &str) -> Self {
        match name.trim().to_ascii_lowercase().as_str() {
            "linear" => Self::Linear,
            "ease" => Self::Ease,
            "ease_in" | "easein" => Self::EaseIn,
            "ease_out" | "easeout" => Self::EaseOut,
            "ease_in_out" | "easeinout" => Self::EaseInOut,
            _ => Self::FastOutSlowIn,
        }
    }

    pub(crate) fn eval(self, t: f32) -> f32 {
        let u = t.clamp(0.0, 1.0);
        match self {
            Self::Linear => u,
            Self::Ease => cubic_bezier_y(0.25, 0.1, 0.25, 1.0, u),
            Self::EaseIn => cubic_bezier_y(0.42, 0.0, 1.0, 1.0, u),
            Self::EaseOut => cubic_bezier_y(0.0, 0.0, 0.58, 1.0, u),
            Self::EaseInOut => cubic_bezier_y(0.42, 0.0, 0.58, 1.0, u),
            Self::FastOutSlowIn => cubic_bezier_y(0.4, 0.0, 0.2, 1.0, u),
        }
    }
}

fn cubic_bezier_y(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    let mut s = x;
    for _ in 0..5 {
        let inv = 1.0 - s;
        let bx = 3.0 * inv * inv * s * x1 + 3.0 * inv * s * s * x2 + s * s * s;
        let dbx = 3.0 * inv * inv * x1 + 6.0 * inv * s * (x2 - x1) + 3.0 * s * s * (1.0 - x2);
        if dbx.abs() < 1e-5 {
            break;
        }
        s = (s - (bx - x) / dbx).clamp(0.0, 1.0);
    }
    let inv = 1.0 - s;
    3.0 * inv * inv * s * y1 + 3.0 * inv * s * s * y2 + s * s * s
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum AnimSpec {
    Spring { damping_ratio: f32, stiffness: f32 },
    Tween { duration_s: f32, easing: EasingKind },
}

impl Default for AnimSpec {
    fn default() -> Self {
        Self::Spring {
            damping_ratio: 0.75,
            stiffness: 400.0,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct AnimTrack {
    pub(crate) value: f32,
    velocity: f32,
    start: f32,
    pub(crate) target: f32,
    elapsed_s: f32,
    spec: AnimSpec,
    pub(crate) running: bool,
}

impl AnimTrack {
    pub(crate) fn new(initial: f32) -> Self {
        Self {
            value: initial,
            velocity: 0.0,
            start: initial,
            target: initial,
            elapsed_s: 0.0,
            spec: AnimSpec::default(),
            running: false,
        }
    }

    pub(crate) fn snap_to(&mut self, value: f32) {
        self.value = value;
        self.velocity = 0.0;
        self.start = value;
        self.target = value;
        self.elapsed_s = 0.0;
        self.running = false;
    }

    pub(crate) fn animate_to(&mut self, target: f32, spec: AnimSpec) {
        if (self.target - target).abs() < 1e-4 && (self.value - target).abs() < 1e-4 {
            self.running = false;
            return;
        }
        if (self.target - target).abs() >= 1e-4 || !self.running {
            self.start = self.value;
            self.target = target;
            self.elapsed_s = 0.0;
            self.spec = spec;
            self.running = true;
        }
    }

    pub(crate) fn step(&mut self, dt_s: f32) -> bool {
        if !self.running {
            return false;
        }
        match self.spec {
            AnimSpec::Tween { duration_s, easing } => {
                if duration_s <= 1e-4 {
                    self.snap_to(self.target);
                    return false;
                }
                self.elapsed_s += dt_s;
                let t = (self.elapsed_s / duration_s).clamp(0.0, 1.0);
                self.value = self.start + (self.target - self.start) * easing.eval(t);
                if t >= 1.0 {
                    self.snap_to(self.target);
                }
            }
            AnimSpec::Spring {
                damping_ratio,
                stiffness,
            } => {
                let k = stiffness.clamp(1.0, 10_000.0);
                let zeta = damping_ratio.clamp(0.05, 4.0);
                let c = 2.0 * zeta * k.sqrt();
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "dt_s is clamped to [0, 0.05] so substeps is bounded to 1..=16"
                )]
                let substeps = ((dt_s / 0.004).ceil() as usize).clamp(1, 16);
                let h = dt_s / f32::from(u16::try_from(substeps).unwrap_or(16));
                for _ in 0..substeps {
                    let disp = self.value - self.target;
                    let accel = -k * disp - c * self.velocity;
                    self.velocity += accel * h;
                    self.value += self.velocity * h;
                }
                if (self.value - self.target).abs() < 0.001 && self.velocity.abs() < 0.01 {
                    self.snap_to(self.target);
                }
            }
        }
        self.running
    }
}
