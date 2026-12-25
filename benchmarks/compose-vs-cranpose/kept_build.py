"""The harness's own tools for a phone, built on this machine when their
sources change and kept between runs."""

import hashlib
import subprocess


def kept_build(source, names, folder, *arguments):
    """Builds `source`'s `names` into `folder` with its `build.sh ARGUMENTS
    FOLDER`, unless `folder` keeps a build of the same sources, whose hash
    `build.sh` writes there. Returns why it does not build, or None."""
    digest = hashlib.sha256(b''.join((source / name).read_bytes() for name in names)).hexdigest()
    built = folder / 'source-sha256'
    if built.exists() and built.read_text().strip() == digest:
        return None
    result = subprocess.run(['sh', str(source / 'build.sh'), *arguments, str(folder)], capture_output=True, text=True)
    return f'{source.name} did not build: {result.stderr.strip()[-300:]}' if result.returncode else None
