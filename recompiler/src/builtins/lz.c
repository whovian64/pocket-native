/* words: E92D0FF0 E1A03002 E5904000 E5D05003 E5D0C000 E3C444FF E1844C05 E31C000F E1A07424 13A08001
   03A08000 E20C40F0 E3540010 1A000004 E31C000F 0A000005 E20CC00F E35C0001 0A000002 E8BD0FF0
   E3E00000 E12FFF1E E3510004 E1A0C001 9A000024 E3570000 E2805004 E24C6004 1A000008 E3560004
   BA00001E E5950000 E5D51003 E2855004 E3C004FF E2466004 E1907C01 0A00005E E4D59001 E2466001
   E3560000 A3A0A000 BA000012 E3190080 0A000013 E5D51000 E3580000 E1A00221 02800003 0A000004
   E3500001 0A000013 E3500000 12800001 0A00001A E4D51001 E2566002 E4D5C001 E1A01E01 E18C1A21
   E2811001 5A00001A E8BD0FF0 E3E00001 E12FFF1E E4D50001 E2466001 E3560000 A2477001 E4C30001
   BAFFFFF6 EA000035 E1A00E01 E5D51001 E5F5C002 E1A00820 E2466002 E1800201 E180022C E2800C01
   E2800011 EAFFFFE4 E1A00E01 E5F51001 E1A00C20 E2466001 E1800221 E2800011 EAFFFFDD E1500007
   9043C001 9152000C 9A000002 E8BD0FF0 E3E00003 E12FFF1E E5DCC000 E0477000 E2400001 E3700106
   E4C3C001 9A000005 E043C001 E2500001 E5DCC000 E4C3C001 1AFFFFFA EA000011 E3500000 DA00000F
   E0431001 E3100001 E243C001 E2411001 0A000001 E5F14001 E5EC4001 E1B040C0 0A000005 E5D1B001
   E2544001 E5CCB001 E5F1B002 E5ECB002 1AFFFFF9 E0833000 E3570000 0A000004 E28AA001 E35A0008
   E1A09089 3AFFFFA6 EAFFFFA0 E3560020 E8BD0FF0 C3E00002 D3A00000 E12FFF1E */
#include "overrides.h"

/* the runtime's LZ10/LZ11 decompressor, (source, source size, destination),
   0 when it worked, -1 for another kind of data, -2 when the source ran
   out, -3 when more than 32 bytes of it were left, -4 for a copy from
   before the destination or past the size */
RECOMP_OVERRIDE(ADDRESS) {
    uint32_t src = ctx->r[0], left = ctx->r[1], dst = ctx->r[2], start = ctx->r[2];
    uint32_t type = mem_read8(ctx, src);
    uint32_t size = mem_read32(ctx, src) >> 8;
    int wide = (type & 0xF) != 0;
    int32_t result = 0;
    if ((type & 0xF0) != 0x10 || (type & 0xF) > 1) {
        ctx->r[0] = (uint32_t)-1;
        RETURN_TO(ctx->r[14]);
    }
    if (left <= 4) {
        ctx->r[0] = (uint32_t)-2;
        RETURN_TO(ctx->r[14]);
    }
    src += 4;
    int32_t remaining = (int32_t)(left - 4);
    if (size == 0) {
        if (remaining < 4) {
            ctx->r[0] = (uint32_t)-2;
            RETURN_TO(ctx->r[14]);
        }
        size = mem_read32(ctx, src);
        src += 4;
        remaining -= 4;
    }
    while (size != 0) {
        uint32_t flags = mem_read8(ctx, src++);
        if (--remaining < 0) {
            result = -2;
            goto done;
        }
        for (int bit = 0; bit < 8 && size != 0; bit++, flags <<= 1) {
            if (!(flags & 0x80)) {
                uint8_t value = mem_read8(ctx, src++);
                remaining--;
                if (remaining >= 0)
                    size--;
                mem_write8(ctx, dst++, value);
                if (remaining < 0) {
                    result = -2;
                    goto done;
                }
                continue;
            }
            uint32_t first = mem_read8(ctx, src);
            uint32_t length = first >> 4;
            if (!wide) {
                length += 3;
            } else if (length == 1) {
                uint32_t b1 = mem_read8(ctx, src + 1), b2 = mem_read8(ctx, src + 2);
                length = (((first & 0xF) << 12) | (b1 << 4) | (b2 >> 4)) + 0x111;
                src += 2;
                remaining -= 2;
            } else if (length == 0) {
                uint32_t b1 = mem_read8(ctx, src + 1);
                length = (((first & 0xF) << 4) | (b1 >> 4)) + 0x11;
                src += 1;
                remaining -= 1;
            } else {
                length += 1;
            }
            uint32_t high = mem_read8(ctx, src++);
            uint32_t low = mem_read8(ctx, src++);
            remaining -= 2;
            uint32_t distance = (((high << 28) >> 20) | low) + 1;
            if (remaining < 0) {
                result = -2;
                goto done;
            }
            if (length > size || dst - distance < start) {
                result = -4;
                goto done;
            }
            size -= length;
            for (uint32_t i = 0; i < length; i++, dst++)
                mem_write8(ctx, dst, mem_read8(ctx, dst - distance));
        }
    }
    result = remaining > 32 ? -3 : 0;
done:
    ctx->r[3] = dst;
    ctx->r[0] = (uint32_t)result;
    RETURN_TO(ctx->r[14]);
}
