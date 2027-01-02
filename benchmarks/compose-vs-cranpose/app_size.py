"""The files of the app artifact supplied to the benchmark and their logical bytes."""


def artifact_files(path):
    if path.is_file():
        return [path]
    if not path.is_dir():
        raise FileNotFoundError(path)
    # A macOS framework bundle links several names to its versioned library.
    return [file for file in path.rglob('*') if not file.is_symlink() and file.is_file()]


def artifact_bytes(path):
    return sum(file.stat().st_size for file in artifact_files(path))
