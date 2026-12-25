"""An Android app's first present with content.

SurfaceFlinger dates every present of an app's layer, an empty one too:
Cranpose presents a cleared image as soon as it has a surface, React Native an
empty root view. Android tells nobody but a screen recorder what a present
shows. So each app also starts beside its measured starts while `ScreenWatch`
mirrors the screen in small, which would slow a measured start. The watched
starts tell how many presents come before the content and how long that takes
(`Content`), and a measured start's first frame is its present at that place.

A picture of the screen shows content by the rule of the other boards
(`showsContent` in FrameCount.app, `presentwatch` on Linux): its pixels differ
by more than 8 steps in a channel. Android's starting window covers the app
until it has drawn and can be a gradient itself; it then fades out, which only
narrows that range. So the range counts beyond the narrowest one before it.

An app's build shows its content at the same place every time, so the watched
result is kept with the hash of its package (`kept`).
"""

import hashlib
import json
import os
import statistics
import subprocess
import threading
import time
from dataclasses import asdict, dataclass, replace
from pathlib import Path

from kept_build import kept_build
from measure import load_extras

HERE = Path(__file__).resolve().parent
SOURCE = HERE / 'screenwatch'
CACHE = Path(os.environ.get('PERF_FIRST_CONTENT') or Path.home() / '.cache/cranpose/first_content')
REMOTE_WATCH = '/data/local/tmp/screenwatch.dex'
WATCH = ['env', f'CLASSPATH={REMOTE_WATCH}', 'app_process', '/', 'ScreenWatch']
TOLERANCE = 8
# How long past the end of its start a watch may stay silent before it counts
# as lost with its connection, in seconds.
PATIENCE_S = 30
# How many refreshes at most a present comes after the time of the picture that
# shows it, and before it: 3 to 30 ms after it on a Mate 20 X; 64 ms after it to
# 21 ms before it on a Mi TV Stick, which can draw the small picture last.
LATE, EARLY = 6, 1.5


@dataclass(frozen=True)
class Content:
    """Where an app's first content comes: after how many empty presents, and
    how many milliseconds after its first present. `seen` tells whether the
    empty ones were on the screen, or Android's starting window hid them."""
    empty_presents: int
    after_ms: float
    seen: bool = True

    def place(self, frame_ms):
        """Its place among a measured start's presents, or None where the
        start ended before it. The present of the same number counts unless its
        time is another's: a WebView presents two to four empty frames within
        0.1 s and the page 0.7 s after them. Then the nearest in time counts."""
        if not frame_ms:
            return None
        after = [at - frame_ms[0] for at in frame_ms]
        number = self.empty_presents
        if number < len(after) and self.after_ms / 2 <= after[number] <= self.after_ms * 2:
            return number
        late = [index for index, at in enumerate(after) if at >= self.after_ms / 2]
        return min(late, key=lambda index: abs(after[index] - self.after_ms), default=None)


class Watched:
    """What `ScreenWatch` has printed of a start so far."""

    def __init__(self):
        self.pictures = []
        self.presents = []
        self.uncovered = None
        self.polled = self.refresh = 0
        self.failure = None

    def read(self, line):
        """Takes one line; true when it can settle the content."""
        match line.split():
            case ['picture', at, spread, pixels]:
                self.pictures.append((int(at), int(spread), pixels))
            case ['present', at]:
                self.presents.append(int(at))
            case ['uncovered', at]:
                self.uncovered = int(at)
            case ['polled', at, refresh]:
                self.polled, self.refresh = int(at), int(refresh)
                return True
            case ['failed', *_]:
                self.failure = line.strip()
        return False

    def content(self):
        """The first content, or None as long as it is not known."""
        if not self.presents:
            return None
        # The last picture without the app, and the time of the one before the
        # content. That one shows the app empty when it differs from the
        # starting window, or when that window is gone. Otherwise the window
        # hid the app up to now.
        cover, narrowest, seen, empty = None, 255, False, 0
        for at, spread, pixels in self.pictures:
            if at < self.presents[0] - LATE * self.refresh:
                cover = pixels
            elif spread > narrowest + TOLERANCE:
                if self.polled < at + LATE * self.refresh:
                    return None
                seen = seen or self.uncovered is not None and self.uncovered < at
                if seen:
                    # The content came with this picture's present.
                    earliest = max(at - EARLY * self.refresh, empty + self.refresh)
                    shown = next((time for time in self.presents if time > earliest), None)
                else:
                    # The window went and left the app's newest present.
                    shown = max((time for time in self.presents if time <= at + self.refresh), default=self.presents[0])
                if shown is None:
                    return None
                return Content(self.presents.index(shown), round((shown - self.presents[0]) / 1e6, 1), seen)
            else:
                seen, empty = pixels != cover, at
            narrowest = min(narrowest, spread)
        return None


def stage_watch(device):
    """Puts `ScreenWatch` on the phone. Returns whether it can watch this
    phone's screen; where it cannot, the reason is printed and every start
    counts from its first present of any kind."""
    failure = kept_build(SOURCE, ['ScreenWatch.java'], CACHE / 'screenwatch')
    if failure is None:
        device.adb('push', str(CACHE / 'screenwatch' / 'screenwatch.dex'), REMOTE_WATCH)
        said = device.shell(*WATCH, check=False)
        if 'ready' in said.split():
            return True
        failure = f'the screen cannot be watched: {said.strip()[-300:]}'
    print(f'{failure}; every first frame is the first present of any kind', flush=True)
    return False


def watch_start(device, target, start_args, run_s, log):
    """One start of `target` beside `ScreenWatch`, ended as soon as its first
    content is known: that content, or None without any within `run_s` or
    before the watch failed. What the watch printed goes to `log`."""
    target.prepare(device)
    watched = Watched()
    command = device.shell_command(*WATCH, target.layer_pattern, f'{run_s:.2f}', *start_args)
    with subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True) as process, \
            log.open('w') as lines:
        lost = threading.Timer(run_s + PATIENCE_S, process.kill)
        lost.start()
        content = None
        for line in process.stdout:
            lines.write(line)
            if watched.read(line):
                content = watched.content()
            if content or watched.failure:
                break
        lost.cancel()
        process.kill()
    target.stop(device)
    if content is None:
        print(f'{target.name:10} showed no content: {watched.failure or "see " + log.name}', flush=True)
    return content


def agreed(watch):
    """The content that two watched starts put at one place, the middle one of
    three otherwise, and the starts it took. One start without content, as when
    the phone's link broke, is made up for; None after a second one."""
    starts, blank = [], 0
    while len(starts) < 3:
        content = watch()
        if content is None:
            blank += 1
            if blank == 2:
                return None, starts
            continue
        starts.append(content)
        same = [other.after_ms for other in starts if other.empty_presents == content.empty_presents]
        if len(same) == 2:
            return replace(content, after_ms=round(statistics.mean(same), 1)), starts
    return sorted(starts, key=lambda other: other.after_ms)[1], starts


def kept(device, target, start_args, start):
    """The file that keeps the content of this start of this very build on
    this very system by this very rule."""
    package = device.shell('pm', 'path', target.package).split()[0].removeprefix('package:')
    build = device.shell('sha256sum', package).split()[0]
    system = device.shell('getprop', 'ro.build.fingerprint').strip()
    rule = hashlib.sha256((SOURCE / 'ScreenWatch.java').read_bytes() + Path(__file__).read_bytes()).hexdigest()
    key = json.dumps([build, system, rule, list(start_args), start])
    return CACHE / f'{target.name}-{hashlib.sha256(key.encode()).hexdigest()[:16]}.json'


def first_content(device, target, start_args, start, run_s, destination):
    """The first content of `target`'s `start`, watched now or kept from an
    earlier run, as a record of the run: `Content`, the starts that told it,
    and how far apart they put it (`spread_ms`, 0 where they agree on the
    place). None where a start showed none."""
    file = kept(device, target, start_args, start)
    if file.exists():
        return json.loads(file.read_text())

    def watch():
        if start == 'first':
            target.reset(device)
        log = destination / f'watch-{target.name}-{start}-{time.time_ns() // 1_000_000}.txt'
        return watch_start(device, target, start_args, run_s, log)

    content, starts = agreed(watch)
    if content is None:
        return None
    after = [other.after_ms for other in starts]
    agree = len({other.empty_presents for other in starts}) == 1
    record = {**asdict(content), 'spread_ms': 0.0 if agree else round(max(after) - min(after), 1),
              'watched': [asdict(other) for other in starts]}
    file.parent.mkdir(parents=True, exist_ok=True)
    file.write_text(json.dumps(record))
    return record


def date_first_frames(device, target, scenario, args, legs):
    """Moves the first frame of `target`'s `legs` of `scenario`, measured with
    `args`, to the present with their first content, and writes how long their
    empty window was on the screen before it as `blank_s`. Returns the content
    of each start. It runs after the legs: the second start's watch finds what their
    second start left, before the first one's clears the app's data."""
    contents = {}
    start_args = target.start_args(scenario, load_extras(scenario, args).split())
    for start in ('second', 'first'):
        dated = [leg for leg in legs if leg['start'] == start and leg['frame_ms']]
        if not dated:
            continue
        try:
            content = first_content(device, target, start_args, start, args.run, args.output)
        except (RuntimeError, OSError) as failure:
            print(f'{target.name:10} {start:6} has no first frame: {failure}', flush=True)
            content = None
        contents[start] = content
        found = content and Content(content['empty_presents'], content['after_ms'], content['seen'])
        for leg in dated:
            presents = leg['frame_ms']
            place = found.place(presents) if found else None
            if place is None:
                leg['first_frame_s'] = leg['blank_s'] = None
                print(f'{target.name:10} {start:6} has no first frame with content', flush=True)
                continue
            blank_ms = presents[place] - presents[0] if found.seen else 0.0
            leg['first_frame_s'], leg['blank_s'] = round(presents[place] / 1e3, 4), round(blank_ms / 1e3, 4)
            print(f'{target.name:10} {start:6} first frame with content {presents[place]:.0f} ms, '
                  f'{blank_ms:.0f} of them an empty window', flush=True)
    return contents
