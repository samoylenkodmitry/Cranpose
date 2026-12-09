"""The starts a round measures and the frames in each second from a launch."""

import math

# The two starts every round measures of each app: its first start after its
# install, with what it keeps between launches cleared as an install leaves
# it (its compiled shaders among them), and its second start after that.
STARTS = ('first', 'second')


def per_second(times, launched, run_s):
    """Frames presented in each second from `launched` to `launched + run_s`,
    the last one partial when the span is, from their presentation times, all
    on one clock in seconds."""
    counts = [0] * math.ceil(run_s)
    for time in times:
        second = int(time - launched)
        if 0 <= second < len(counts):
            counts[second] += 1
    return counts
