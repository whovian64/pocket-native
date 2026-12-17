/* words: E3B02000 E0713120 3A?????? E07132A0 3A?????? E0713420 3A?????? E0713620 3A?????? E0713820
   3A?????? EA?????? */
#include "overrides.h"

/* rvct's unsigned divide, the quotient in r0 and the remainder in r1, the
   rest its callers don't count on. its loop lies apart from it, so the words
   leave out where it branches. by zero it goes through the original, which
   calls __aeabi_idiv0. it takes as many instructions as the original */
RECOMP_OVERRIDE(ADDRESS) {
    uint32_t n = ctx->r[0], d = ctx->r[1], cost;
    if (UNLIKELY(!d)) {
        CALL(RECOMP_ORIGINAL(ADDRESS));
        return;
    }
    if (n >> 2 < d) cost = 19;
    else if (n >> 5 < d) cost = 28;
    else if (n >> 8 < d) cost = 37;
    else if (n >> 12 < d) cost = 50;
    else if (n >> 16 < d) cost = 62;
    else {
        uint32_t bytes = n >> 16 >= d << 8 ? 2 : 1;
        cost = (n >> 12 < d << 8 * bytes ? 59 : 72) + 26 * bytes;
    }
    ctx->r[0] = n / d;
    ctx->r[1] = n % d;
    ctx->budget -= cost;
    RETURN_TO(ctx->r[14]);
}
