// The Mali GPU's active cycles, read from the GPU-wide hardware counters by a
// process of its own, so the measured app runs untouched.
// Usage: mali_cycles INTERVAL_MS LAST_S
// Every INTERVAL_MS until it is killed or has run LAST_S seconds, prints `M <uptime s> <cycles>`: the
// cycles the GPU was active since the line before, at the time on
// /proc/uptime's clock (CLOCK_BOOTTIME). Each line is flushed as it is
// printed, so a sampler that kills the process keeps every line. A GPU it
// cannot read prints one `M_FAILED <reason>` line and exits.
#include <hwcpipe/counter_database.hpp>
#include <hwcpipe/gpu.hpp>
#include <hwcpipe/sampler.hpp>

#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <ctime>
#include <thread>

namespace {

// Starting the counters fails now and then while another reader closes: on
// the Mate 20 X, two of three starts right after the last reader ended.
constexpr int START_ATTEMPTS = 10;
constexpr auto START_RETRY = std::chrono::milliseconds(100);

double uptime_s() {
    timespec now{};
    clock_gettime(CLOCK_BOOTTIME, &now);
    return static_cast<double>(now.tv_sec) + static_cast<double>(now.tv_nsec) / 1e9;
}

int failed(const char *step, const char *reason) {
    std::printf("M_FAILED %s: %s\n", step, reason);
    std::fflush(stdout);
    return 1;
}

}  // namespace

int main(int argc, char **argv) {
    const int interval_ms = argc > 1 ? std::atoi(argv[1]) : 0;
    const int last_s = argc > 2 ? std::atoi(argv[2]) : 0;
    if (interval_ms <= 0 || last_s <= 0) {
        std::fprintf(stderr, "usage: mali_cycles INTERVAL_MS LAST_S\n");
        return 2;
    }
    auto gpu = hwcpipe::gpu(0);
    if (!gpu) {
        return failed("gpu", "no Mali GPU");
    }
    auto config = hwcpipe::sampler_config(gpu);
    if (auto ec = config.add_counter(MaliGPUActiveCy)) {
        return failed("counter", ec.message().c_str());
    }
    auto sampler = hwcpipe::sampler<>(config);
    std::error_code started;
    for (int attempt = 0; attempt < START_ATTEMPTS; ++attempt) {
        started = sampler.start_sampling();
        if (!started) {
            break;
        }
        std::this_thread::sleep_for(START_RETRY);
    }
    if (started) {
        return failed("start", started.message().c_str());
    }
    hwcpipe::counter_sample sample;
    auto next = std::chrono::steady_clock::now();
    const auto last = next + std::chrono::seconds(last_s);
    while (next < last) {
        next += std::chrono::milliseconds(interval_ms);
        std::this_thread::sleep_until(next);
        if (auto ec = sampler.sample_now()) {
            return failed("sample", ec.message().c_str());
        }
        if (auto ec = sampler.get_counter_value(MaliGPUActiveCy, sample)) {
            return failed("read", ec.message().c_str());
        }
        const auto cycles = sample.type == hwcpipe::counter_sample::type::uint64
                                ? sample.value.uint64
                                : static_cast<unsigned long long>(sample.value.float64);
        std::printf("M %.3f %llu\n", uptime_s(), static_cast<unsigned long long>(cycles));
        std::fflush(stdout);
    }
    return 0;
}
