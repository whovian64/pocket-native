#include "overrides.h"

/* the bytes compared eight at a time, kept a loop rather than made a call
   to the C library's memcmp, which Android's loader leaves unresolved */
#ifdef __clang__
__attribute__((no_builtin("memcmp")))
#else
__attribute__((optimize("no-tree-loop-distribute-patterns")))
#endif
static int32_t compare(const uint8_t *a, const uint8_t *b, uint32_t size) {
    uint32_t i = 0;
    for (; i + 8 <= size; i += 8) {
        uint64_t x, y;
        __builtin_memcpy(&x, a + i, 8);
        __builtin_memcpy(&y, b + i, 8);
        if (x != y)
            break;
    }
    for (; i < size; i++)
        if (a[i] != b[i])
            return (int32_t)a[i] - (int32_t)b[i];
    return 0;
}

/* the runtime's memcmp (a, b, size), Thumb, done natively: the difference
   of the first bytes that differ, as the title's own gives it */
RECOMP_OVERRIDE(0x00102A67) {
    uint32_t a = ctx->r[0], b = ctx->r[1], size = ctx->r[2];
    int32_t result = 0;
    /* movs r3, r0; orrs r3, r1 as decoded, else another version of the
       title, which runs as it is */
    if (mem_read32(ctx, 0x00102A64) >> 16 != 0x0003u || mem_read32(ctx, 0x00102A68) != 0xB510430Bu) {
        CALL(RECOMP_ORIGINAL(0x00102A67));
        return;
    }
#ifdef RECOMP_FASTMEM
    result = compare(RECOMP_VIEW(ctx) + a, RECOMP_VIEW(ctx) + b, size);
#else
    for (uint32_t i = 0; i < size; i++) {
        uint8_t x = mem_read8(ctx, a + i), y = mem_read8(ctx, b + i);
        if (x != y) {
            result = (int32_t)x - (int32_t)y;
            break;
        }
    }
#endif
    ctx->r[0] = (uint32_t)result;
    RETURN_TO(ctx->r[14]);
}
