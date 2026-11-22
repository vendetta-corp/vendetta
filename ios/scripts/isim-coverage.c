// What the app's -profile-generate build ran, for isim-impact.py: vendetta_isim_write_counters
// writes one line on stderr with the index of each nonzero profile counter, in hex. The app's
// __llvm_prf_cnts section holds one 64-bit count per region; a function's first region is its
// entry. isim's apps see their own file system, and isim ends a test run without exit handlers,
// so a test observer in the isim copy of VendettaTests calls it as each test case finishes
// (isim-coverage-shim.py) and the line lands in the test's log. This stands in for LLVM's
// profile runtime, which the Linux toolchain has no simulator build of.
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>

int __llvm_profile_runtime;

extern uint64_t counters_start __asm("section$start$__DATA$__llvm_prf_cnts");
extern uint64_t counters_end __asm("section$end$__DATA$__llvm_prf_cnts");

void vendetta_isim_write_counters(void) {
    // One write, so other output cannot land inside the line.
    size_t size = 64 + 17 * (size_t)(&counters_end - &counters_start), n = 0;
    char *line = malloc(size);
    if (!line)
        return;
    n += snprintf(line + n, size - n, "\nVENDETTA-COVERAGE:");
    for (const uint64_t *c = &counters_start; c < &counters_end; c++)
        if (*c)
            n += snprintf(line + n, size - n, " %lx", (unsigned long)(c - &counters_start));
    n += snprintf(line + n, size - n, " end\n");
    write(2, line, n);
    free(line);
}
