/* words: E92D47F0 E2522020 3A000009 E8B10078 F5D1F040 E8B10780 E8A00078 E2522020 E8A00780 28B10078
   F5D1F040 28B10780 2AFFFFF8 E1B0CE02 28B15018 28A05018 48B10018 48A00018 E8BD47F0 E1B0CF02
   24913004 24803004 012FFF1E E1B02F82 20D130B2 44D12001 20C030B2 44C02001 E12FFF1E */
#include "overrides.h"

/* eight bytes a step, kept a loop rather than made a call to the C
   library's memcpy, which Android's loader leaves unresolved */
#ifdef __clang__
__attribute__((no_builtin("memcpy")))
#else
__attribute__((optimize("no-tree-loop-distribute-patterns")))
#endif
static void copy(uint8_t *dst, const uint8_t *src, uint32_t size) {
    for (; size >= 8; size -= 8, dst += 8, src += 8) {
        uint64_t word;
        __builtin_memcpy(&word, src, 8);
        __builtin_memcpy(dst, &word, 8);
    }
    for (; size; size--)
        *dst++ = *src++;
}

/* the runtime's memcpy for aligned regions, (destination, source, size),
   32 bytes a step through eight registers. it leaves the destination and
   the source past what it copied, the rest its callers don't count on.
   regions that overlap go through the original, whose blocks a native
   copy doesn't repeat */
RECOMP_OVERRIDE(ADDRESS) {
    uint32_t dst = ctx->r[0], src = ctx->r[1], size = ctx->r[2];
    if (dst - src < size || src - dst < size) {
        CALL(RECOMP_ORIGINAL(ADDRESS));
        return;
    }
#ifdef RECOMP_FASTMEM
    copy(RECOMP_VIEW(ctx) + dst, RECOMP_VIEW(ctx) + src, size);
#else
    for (uint32_t i = 0; i < size; i++)
        mem_write8(ctx, dst + i, mem_read8(ctx, src + i));
#endif
    ctx->r[0] = dst + size;
    ctx->r[1] = src + size;
    RETURN_TO(ctx->r[14]);
}
