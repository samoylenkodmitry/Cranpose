// A launch with no pipeline cache file compiles its pipelines on several
// compiler threads at once, then writes them to the file. Each launch runs in
// a child process, so a crash of its cache writer fails the test.

#![forbid(unsafe_code)]

const TEST_NAME: &str = "a_cold_launch_of_liquid_controls_writes_its_pipeline_cache";
// libtest options whose value follows them as the next argument.
const VALUED_OPTIONS: [&str; 6] = [
    "--test-threads",
    "--skip",
    "--logfile",
    "--format",
    "--color",
    "-Z",
];

#[expect(
    clippy::print_stdout,
    reason = "cargo test and nextest read libtest list and result lines"
)]
fn main() {
    #[cfg(target_os = "macos")]
    if let Some(cache) = macos::child_cache_file() {
        macos::child(cache);
        return;
    }
    let mut list = false;
    let mut ignored = false;
    let mut exact = false;
    let mut filters = Vec::new();
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--bench" => return,
            "--list" => list = true,
            "--ignored" => ignored = true,
            "--exact" => exact = true,
            option if VALUED_OPTIONS.contains(&option) => {
                arguments.next();
            }
            option if option.starts_with('-') => {}
            filter => filters.push(filter.to_owned()),
        }
    }
    let selected = filters.iter().all(|filter| {
        if exact {
            filter == TEST_NAME
        } else {
            TEST_NAME.contains(filter.as_str())
        }
    });
    let runs_here = cfg!(target_os = "macos") && !ignored && selected;
    if list {
        if runs_here {
            println!("{TEST_NAME}: test");
        }
        return;
    }
    if !runs_here {
        return;
    }
    #[cfg(target_os = "macos")]
    macos::launches();
    println!("test {TEST_NAME} ... ok");
}

// Metal is the backend whose cache file holds the driver's compiled
// pipelines: a launch compiles into one binary archive from several threads.
#[cfg(target_os = "macos")]
mod macos {
    use std::{
        fs,
        path::{Path, PathBuf},
        process::Command,
        sync::{Arc, OnceLock, mpsc},
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    use cranpose::{
        AppLauncher, Box, BoxSpec, Color, Column, ColumnSpec, Modifier, Text, TextStyle, composable,
    };
    use cranpose_liquid::prelude::*;
    use cranpose_ui_graphics::{RUNTIME_SHADER_PRELUDE_WGSL, RuntimeShader};

    // The argument that makes this binary a cold launch writing the file
    // named by the argument after it.
    const CHILD: &str = "--cold-launch-writing";
    const CACHE_FILE: &str = "CRANPOSE_PIPELINE_CACHE_FILE";
    const CACHE_ENABLED: &str = "CRANPOSE_PIPELINE_DISK_CACHE";
    const LAUNCHES: usize = 2;
    const WRITE_DEADLINE: Duration = Duration::from_secs(30);
    // Shaders this launch alone draws, which Metal compiles anew.
    const NEW_SHADERS: u32 = 6;

    pub(super) fn launches() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-output")
            .join(format!("cold-launch-{}", std::process::id()));
        fs::create_dir_all(&root).expect("create the cache directory");
        for launch in 0..LAUNCHES {
            let cache = root.join(format!("launch-{launch}.bin"));
            let output = Command::new(std::env::current_exe().expect("test binary"))
                .arg(CHILD)
                .arg(&cache)
                .env(CACHE_FILE, &cache)
                .env(CACHE_ENABLED, "1")
                .output()
                .expect("start a cold launch");
            assert!(
                output.status.success(),
                "cold launch {launch} ended with {}:\n{}\n{}",
                output.status,
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr),
            );
            assert!(
                fs::metadata(&cache).is_ok_and(|file| file.len() > 0),
                "cold launch {launch} wrote no pipeline cache file"
            );
        }
        fs::remove_dir_all(&root).expect("remove the cache directory");
    }

    pub(super) fn child_cache_file() -> Option<PathBuf> {
        let mut arguments = std::env::args_os().skip(1);
        (arguments.next()? == CHILD).then(|| PathBuf::from(arguments.next().expect("cache file")))
    }

    pub(super) fn child(cache: PathBuf) {
        let (sender, receiver) = mpsc::sync_channel(1);
        AppLauncher::new()
            .with_title("Cold launch")
            .with_size(1080, 860)
            .with_headless(true)
            .with_test_driver(move |robot| {
                let started = Instant::now();
                let mut result = Ok(());
                while !fs::metadata(&cache).is_ok_and(|file| file.len() > 0) {
                    if started.elapsed() > WRITE_DEADLINE {
                        result = Err(format!("no cache file after {WRITE_DEADLINE:?}"));
                        break;
                    }
                    if let Err(error) = robot.pump_frames(1) {
                        result = Err(error);
                        break;
                    }
                }
                let exited = robot.exit();
                sender
                    .send(result.and(exited))
                    .expect("the launch waits for the driver's result");
            })
            .try_run(Controls)
            .expect("launch");
        receiver
            .recv()
            .expect("the driver reports")
            .expect("the launch writes its cache");
    }

    // A shader with a constant no earlier launch used, so its compile takes
    // long enough to overlap the other compiles of this launch.
    fn new_shader(salt: u128, index: u32) -> RuntimeShader {
        let steps: String = (0..120)
            .map(|step| {
                format!(
                    "v = sin(v * {}.13 + vec4<f32>({salt}.0, {index}.0, p.y, 1.0)) * cos(v.yzwx * {}.7);\n",
                    step % 7 + 1,
                    step % 3 + 1
                )
            })
            .collect();
        RuntimeShader::from_shared_source(Arc::from(format!(
            "{RUNTIME_SHADER_PRELUDE_WGSL}
@fragment
fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
    let p = input.position;
    var v = vec4<f32>(p.x, p.y, 0.5, 1.0);
    {steps}
    return clamp(v, vec4<f32>(0.0), vec4<f32>(1.0));
}}"
        )))
    }

    // One salt per launch, so a recomposition draws the same shaders.
    fn launch_salt() -> u128 {
        static SALT: OnceLock<u128> = OnceLock::new();
        *SALT.get_or_init(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock after the epoch")
                .as_nanos()
        })
    }

    #[composable]
    fn Controls() {
        let salt = launch_salt();
        LiquidTheme(
            LiquidThemeSpec::system_with_accent(
                SchemeMode::Light,
                Color::from_rgb_u8(255, 107, 53),
            ),
            move || {
                Column(
                    Modifier::empty().fill_max_size().padding(24.0),
                    ColumnSpec::default(),
                    move || {
                        Text("Cold launch", Modifier::empty(), TextStyle::default());
                        LiquidActivityIndicator(
                            Modifier::empty(),
                            LiquidActivityIndicatorSize::Medium,
                            None,
                        );
                        GlassButton(
                            Modifier::empty(),
                            GlassButtonSpec::prominent(),
                            || {},
                            || GlassButtonLabel("Scan".into(), GlassButtonSpec::prominent()),
                        );
                        LiquidChip(Modifier::empty(), true, || {}, "All".into());
                        LiquidChip(Modifier::empty(), false, || {}, "Builds".into());
                        LiquidCheckbox(Modifier::empty(), true, |_| {});
                        LiquidLinearProgressIndicator(Modifier::empty().fill_max_width(), 0.4);
                        for index in 0..NEW_SHADERS {
                            Box(
                                Modifier::empty()
                                    .width(40.0)
                                    .height(40.0)
                                    .shader_background(new_shader(salt, index)),
                                BoxSpec::default(),
                                || {},
                            );
                        }
                    },
                );
            },
        );
    }
}
