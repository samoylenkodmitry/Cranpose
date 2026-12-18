/* LD_PRELOAD shim of steady_ledger.sh --heap-spread: moves the start of the
 * C library's heap by SHIFT bytes before the program runs. */
#include <stdlib.h>
#include <unistd.h>

__attribute__((constructor)) static void shift_heap(void) {
    const char *shift = getenv("SHIFT");
    if (shift != NULL) {
        sbrk(atol(shift));
    }
}
