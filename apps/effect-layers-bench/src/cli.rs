pub fn str_arg(name: &str) -> Option<String> {
    let prefix = format!("--{name}=");
    std::env::args().find_map(|arg| arg.strip_prefix(&prefix).map(str::to_owned))
}

pub fn parse_arg<T: std::str::FromStr>(name: &str, default: T) -> T {
    str_arg(name)
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

pub fn has_flag(name: &str) -> bool {
    let flag = format!("--{name}");
    std::env::args().any(|arg| arg == flag)
}
