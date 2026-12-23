/* halves: 0003 430B B510 079B D11C 2A04 D31A C808 C910 1F12 42A3 D0F8 0618 0621 0E00 0E09 1A40 D10E
   0418 0421 0C00 0C09 1A40 D108 0218 0221 0A00 0A09 1A40 D102 0E18 0E21 1A40 BD10 2A00 D003 07D3 D003
   1C52 E007 2000 BD10 7803 780C 1C40 1C49 1B1B D107 7803 780C 1C40 1C49 1B1B D101 1E92 D1F1 0018 BD10 */
#include "overrides.h"

/* the bytes the two start with in common, eight at a time, kept a loop
   rather than made a call to the C library's memcmp, which Android's loader
   leaves unresolved */
#ifdef __clang__
__attribute__((no_builtin("memcmp")))
#else
__attribute__((optimize("no-tree-loop-distribute-patterns")))
#endif
static uint32_t common(Context *ctx, uint32_t a, uint32_t b, uint32_t size) {
    uint32_t i = 0;
#ifdef RECOMP_FASTMEM
    const uint8_t *p = RECOMP_VIEW(ctx) + a, *q = RECOMP_VIEW(ctx) + b;
    for (; i + 8 <= size; i += 8) {
        uint64_t x, y;
        __builtin_memcpy(&x, p + i, 8);
        __builtin_memcpy(&y, q + i, 8);
        if (x != y)
            break;
    }
    while (i < size && p[i] == q[i])
        i++;
#else
    while (i < size && mem_read8(ctx, a + i) == mem_read8(ctx, b + i))
        i++;
#endif
    return i;
}

/* rvct's thumb memcmp (a, b, size) done natively: the difference of the first
   bytes that differ. by words, where both are aligned, the original leaves a
   word's second byte's and third's where they are in it. it takes as many
   instructions as the original, by words or by twos of bytes */
RECOMP_OVERRIDE(ADDRESS) {
    uint32_t a = ctx->r[0], b = ctx->r[1], size = ctx->r[2], at = common(ctx, a, b, size);
    uint32_t words = (a | b) & 3 ? 0 : size / 4, left = size - 4 * words, cost = 5, shift = 0;
    if (at < 4 * words) {
        cost += 28 * (at / 4 + 1) + 1;
        shift = at % 4 == 3 ? 0 : 8 * (at % 4);
    } else {
        cost += ((a | b) & 3 ? 0 : 28 * (words + 1)) + 8;
        if (left) {
            uint32_t bytes = at - 4 * words + (at < size);
            cost += 7 * bytes + (bytes & 1 ? left & 1 ? 1 : -1 : 0);
        }
    }
    ctx->r[0] = at < size ? ((uint32_t)mem_read8(ctx, a + at) - mem_read8(ctx, b + at)) << shift : 0;
    ctx->budget -= cost;
    RETURN_TO(ctx->r[14]);
}
