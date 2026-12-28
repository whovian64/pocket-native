#version 450

// the PICA200's fragment stages for one draw, the texture units, fragment
// lighting and the six combiners, then the alpha test. they follow the
// software rasterizer, which follows the hardware.

layout(location = 0) in vec4 in_color;
layout(location = 1) in vec4 in_texcoords01;
layout(location = 2) in vec2 in_texcoord2;
layout(location = 3) noperspective in float in_depth;
layout(location = 4) in vec4 in_quaternion;
layout(location = 5) in vec4 in_view;

layout(location = 0) out vec4 out_color;

// what decides the shape of the fragment stages: the buffer update, the
// texture units' configuration, whether lighting is on and the depth mode. the
// texture reads, the lights, the combiner stages and the alpha test the
// generator writes out for each combination
#if WITH_FOG
layout(constant_id = 24) const uint UPDATE = 0u;
#endif
#if WITH_SHADOW
layout(constant_id = 25) const uint TEXTURE_CONFIG = 0u;
#endif
layout(constant_id = 26) const uint LIGHTING = 0u;
#if WITH_DEPTH
layout(constant_id = 28) const uint DEPTH_MODE = 0u;
#endif
// set, a generic program that reads the above from the draw's registers
// instead, to draw with while the one for its combination compiles. it
// keeps lighting and the procedural texture's switch, a lot of code it goes
// without when they are off
layout(constant_id = 29) const uint DYNAMIC = 0u;
// what a program can't reach the generator leaves out by the WITH_ switches

#if WITH_UNIT0
layout(set = 0, binding = 0) uniform sampler2D texture0;
#endif
#if WITH_UNIT1
layout(set = 0, binding = 1) uniform sampler2D texture1;
#endif
#if WITH_UNIT2
layout(set = 0, binding = 2) uniform sampler2D texture2;
#endif
#if WITH_APART
// ETC1A4's alpha, which the GPU's ETC1 leaves out
layout(set = 0, binding = 3) uniform sampler2D alpha0;
layout(set = 0, binding = 4) uniform sampler2D alpha1;
layout(set = 0, binding = 5) uniform sampler2D alpha2;
#endif
#if WITH_CUBE
layout(set = 0, binding = 6) uniform samplerCube cube0;
#endif
#if WITH_SHADOW_WRITE
layout(binding = 0, r32ui) uniform uimage2D shadow_map;
#endif

struct OptLight {
    // xyz = position (or direction if directional), w = dist_bias
    vec4 pb;
    // x = r_max_sq, y = dist_scale, z = dist_row_v (<0 if none), w = spot_row_v (<0 if none)
    vec4 ds;
    // xyz = spotlight direction, w = spot_min_cos (loaded only after DISTANCE passes)
    vec4 sp;
    // exact 10-bit PICA colors: x = diff|dir<<30, y = amb|shadowed<<31, z = spec0, w = spec1
    uvec4 col;
};

struct Light {
    vec4 specular0;
    vec4 specular1;
    vec4 diffuse;
    vec4 ambient;
    vec4 position;
    vec4 direction;
    vec4 spot;
    // bias and scale into the distance table
    vec4 distance;
    // x, 1 directional, 2 two sided, 4 and 8 geometric factors, 16 distance
    // attenuation, 32 spotlight, 64 shadowed, y, which light it is
    uvec4 flags;
};

layout(std140, set = 0, binding = 3) uniform Draw {
    // per stage the source, operand, combiner, constant and scale registers
    uvec4 tev[12];
    // the buffer update and buffer color registers, the alpha test and the
    // texture unit configuration
    uvec4 misc;
    // per unit the configuration word and the border color
    uvec4 units[3];
    // x, 1 a w-buffer, 2 depth from the fragment's z, y, lighting is on,
    // z and w, the depth map's scale and offset
    uvec4 flags;
    // x, the configuration, y, how many lights, z, bump mapping, w, shadow
    uvec4 light_config;
    // x, fresnel into the primary alpha, y, into the secondary, z, clamp
    // highlights, w, 1 when the half vector is read, 2 the view vector
    uvec4 light_flags;
    // distribution 0 and 1, fresnel, reflection red, green and blue and the
    // spotlight, each whether it is read, its input, abs and scale
    uvec4 lookups[7];
    vec4 global_ambient;
    Light lights[8];
    // the procedural texture's registers, the configuration, the noise's
    // u and v and its frequencies, then its table's configuration and
    // offset
    uvec4 proctex[2];
    // the six combiner stages' constant colors and the buffer color, then in
    // x the alpha test's reference, as floats
    vec4 colors[7];
    vec4 reference;
    // x, the fog's color
    uvec4 fog;
    // compacted active lights (4 vec4 contiguous per light) + metadata (x=count, y=hw_lut_ok|rr_min_sq<<16, z=dir_mask|spec_masks, w=spot_nibbles)
    OptLight opt_lights[8];
    uvec4 light_opt_meta;
};

#if WITH_TABLES
layout(std430, set = 0, binding = 4) readonly buffer Tables {
    // 24 tables of 256 entries, a value and the step to the next, then the
    // procedural texture's noise, color map and alpha map, 128 entries
    // each, and its 256 colors and their steps, two pairs an entry, then
    // the fog's 128, a value and a step
    vec2 tables[];
};
#endif

#if WITH_TABLES
const uint PROCTEX_MAPS = 24u * 256u;
const uint PROCTEX_COLORS = PROCTEX_MAPS + 3u * 128u;
const uint PROCTEX_STEPS = PROCTEX_COLORS + 2u * 256u;
const uint FOG_TABLE = PROCTEX_STEPS + 2u * 256u;
#endif

#if WITH_LIGHTING
const uint DISTRIBUTION0 = 0u;
const uint DISTRIBUTION1 = 1u;
const uint FRESNEL = 3u;
const uint REFLECT_BLUE = 4u;
const uint REFLECT_GREEN = 5u;
const uint REFLECT_RED = 6u;
const uint SPOTLIGHT = 8u;
const uint DISTANCE = 16u;
#endif

#if WITH_DYNAMIC
#if WITH_PAIRS
// a color in pairs of halves. Mali gives each half kept across a branch a
// register of its own, and the generic program, all branches, ran out
#define COLOR uvec2
COLOR keep(vec4 color) {
    return uvec2(packHalf2x16(color.xy), packHalf2x16(color.zw));
}
vec4 kept(COLOR color) {
    return vec4(unpackHalf2x16(color.x), unpackHalf2x16(color.y));
}
#else
#define COLOR vec4
COLOR keep(vec4 color) {
    return color;
}
vec4 kept(COLOR color) {
    return color;
}
#endif
#endif

#if WITH_BORDER
vec4 unpack_color(uint value) {
    return unpackUnorm4x8(value);
}

// whether a unit that clamps to its border color is read outside its texture
bool outside(uint unit, vec2 st) {
    uint config = units[unit].x;
    bool border_s = ((config >> 12) & 3u) == 1u && (st.x < 0.0 || st.x >= 1.0);
    bool border_t = ((config >> 8) & 3u) == 1u && (st.y < 0.0 || st.y >= 1.0);
    return border_s || border_t;
}
#endif

#if WITH_DYNAMIC
// a texture unit's sample, with v = 0 at the bottom row as the PICA has it
// and the border color outside the texture where the unit clamps to it. a
// unit reading a drawn buffer in place has its rows the other way up
COLOR sample_unit(uint unit, vec2 uv) {
    bool in_place = (units[unit].z & 1u) != 0u;
    // the unit's level of detail bias, in 256ths in the word's top half
    float bias = float(int(units[unit].z) >> 16) / 256.0;
    // precise as the combiners are. the coordinate itself the driver may
    // still interpolate a hair apart from one shader to another
    precise vec2 st = vec2(uv.x, in_place ? uv.y : 1.0 - uv.y);
    if (outside(unit, st)) {
        return keep(unpack_color(units[unit].y));
    }
    // on for a unit with its alpha apart
    if (units[unit].w != 0u) {
        if (unit == 0u) {
            return keep(vec4(texture(texture0, st, bias).rgb, texture(alpha0, st, bias).r));
        } else if (unit == 1u) {
            return keep(vec4(texture(texture1, st, bias).rgb, texture(alpha1, st, bias).r));
        }
        return keep(vec4(texture(texture2, st, bias).rgb, texture(alpha2, st, bias).r));
    }
    if (unit == 0u) {
        return keep(texture(texture0, st, bias));
    } else if (unit == 1u) {
        return keep(texture(texture1, st, bias));
    }
    return keep(texture(texture2, st, bias));
}
#endif

#if WITH_LIGHTING
precise float lookup(uint table, uint entry, float delta) {
    vec2 value = tables[table * 256u + entry];
    return value.x + value.y * delta;
}
#endif

#if WITH_PROCTEX
// a procedural texture map read at a coordinate from 0 to 1
precise float proctex_lookup(uint map, float coordinate) {
    float at = coordinate * 128.0;
    uint entry = min(uint(max(at, 0.0)), 127u);
    vec2 value = tables[PROCTEX_MAPS + map * 128u + entry];
    return value.x + (at - float(entry)) * value.y;
}

vec4 proctex_color(uint entry, uint base) {
    return vec4(tables[base + entry * 2u], tables[base + entry * 2u + 1u]);
}

// one of 16 values kept 4 bits each
uint nibble(uvec2 table, uint entry) {
    return ((entry < 8u ? table.x : table.y) >> ((entry & 7u) * 4u)) & 0xFu;
}

// a column or row of the noise's grid, as proctex_random takes it
uint proctex_line(uint at) {
    return (((at % 9u + 2u) * 3u) & 0xFu) ^ nibble(uvec2(0xC7948A40u, 0xB2FBEDF5u), (at / 9u) & 0xFu);
}

// a pseudo-random value from -1 to 1 for a point of the noise's grid
float proctex_random(uint u, uint v) {
    if ((u & 3u) == 1u) {
        v += 4u;
    }
    v ^= (u & 1u) * 6u;
    v += 10u + u;
    v &= 0xFu;
    v ^= nibble(uvec2(0x54708F2Au, 0xE39D62D5u), u);
    return -1.0 + float(v) * 2.0 / 15.0;
}

float proctex_shift(float other, uint mode, uint clamping) {
    float amount = clamping == 3u ? 1.0 : 0.5;
    int o = int(other);
    if (mode == 1u) {
        return amount * float((o / 2) % 2);
    } else if (mode == 2u) {
        return amount * float(((o + 1) / 2) % 2);
    }
    return 0.0;
}

precise float proctex_clamp(float c, uint mode) {
    switch (mode) {
        case 0u: return c > 1.0 ? 0.0 : c;
        case 1u: return min(c, 1.0);
        case 2u: return c - floor(c);
        case 3u: {
            int whole = int(c);
            float part = c - float(whole);
            return (whole % 2) == 0 ? part : 1.0 - part;
        }
        case 4u: return c <= 0.5 ? 0.0 : 1.0;
        default: return clamp(c, 0.0, 1.0);
    }
}

precise float proctex_combine(float u, float v, uint function) {
    float len = sqrt(u * u + v * v);
    switch (function) {
        case 0u: return u;
        case 1u: return u * u;
        case 2u: return v;
        case 3u: return v * v;
        case 4u: return (u + v) * 0.5;
        case 5u: return (u * u + v * v) * 0.5;
        case 6u: return min(len, 1.0);
        case 7u: return min(u, v);
        case 8u: return max(u, v);
        case 9u: return min(((u + v) * 0.5 + len) * 0.5, 1.0);
        default: return 0.0;
    }
}

// texture 3, made up from its coordinates, as the software rasterizer has
// it. precise as the combiners are, as is lighting
precise vec4 procedural(vec2 uv) {
    uint config = proctex[0].x;
    uvec2 clamps = uvec2(config & 7u, (config >> 3) & 7u);
    float u = abs(uv.x);
    float v = abs(uv.y);
    vec2 shifts = vec2(proctex_shift(v, (config >> 16) & 3u, clamps.x), proctex_shift(u, (config >> 18) & 3u, clamps.y));
    if ((config & (1u << 15)) != 0u) {
        uint noise_u = proctex[0].y;
        uint noise_v = proctex[0].z;
        vec2 frequency = unpackHalf2x16(proctex[0].w);
        float x = 9.0 * frequency.x * abs(u + float(noise_u >> 16) / 4096.0);
        float y = 9.0 * frequency.y * abs(v + float(noise_v >> 16) / 4096.0);
        uint xi = uint(x);
        uint yi = uint(y);
        float xf = x - float(xi);
        float yf = y - float(yi);
        uint u0 = proctex_line(xi);
        uint u1 = proctex_line(xi + 1u);
        uint v0 = proctex_line(yi);
        uint v1 = proctex_line(yi + 1u);
        float g0 = proctex_random(u0, v0) * (xf + yf);
        float g1 = proctex_random(u1, v0) * (xf + yf - 1.0);
        float g2 = proctex_random(u0, v1) * (xf + yf - 1.0);
        float g3 = proctex_random(u1, v1) * (xf + yf - 2.0);
        float s = proctex_lookup(0u, xf);
        float t = proctex_lookup(0u, yf);
        float noise = mix(mix(g0, g1, s), mix(g2, g3, s), t);
        u = abs(u + noise * float(int(noise_u << 16) >> 16) / 4095.0);
        v = abs(v + noise * float(int(noise_v << 16) >> 16) / 4095.0);
    }
    u = proctex_clamp(u + shifts.x, clamps.x);
    v = proctex_clamp(v + shifts.y, clamps.y);

    float coordinate = proctex_lookup(1u, proctex_combine(u, v, (config >> 6) & 0xFu));
    uint lut = proctex[1].x;
    float width = float((lut >> 11) & 0xFFu);
    float at = float(proctex[1].y & 0xFFu) + coordinate * max(width - 1.0, 0.0);
    uint filtering = lut & 7u;
    vec4 color;
    if (filtering == 1u || filtering == 3u || filtering == 5u) {
        uint entry = min(uint(max(at, 0.0)), 255u);
        color = proctex_color(entry, PROCTEX_COLORS) + (at - float(entry)) * proctex_color(entry, PROCTEX_STEPS);
    } else {
        color = proctex_color(min(uint(max(round(at), 0.0)), 255u), PROCTEX_COLORS);
    }
    color = clamp(color / 255.0, 0.0, 1.0);
    // alpha of its own skips the color table, the map gives it
    if ((config & (1u << 14)) != 0u) {
        color.a = clamp(proctex_lookup(2u, proctex_combine(u, v, (config >> 10) & 0xFu)), 0.0, 1.0);
    }
    return color;
}
#endif

#if WITH_LIGHTING
precise vec3 rotate(vec4 q, vec3 v) {
    vec3 inner = cross(q.xyz, v);
    return v + 2.0 * cross(q.xyz, inner + v * q.w);
}

precise float quantize(float c) {
    return floor(clamp(c, 0.0, 1.0) * 255.0) / 255.0;
}

#if WITH_DYNAMIC
COLOR pick(uint unit, COLOR textures0, COLOR textures1, COLOR textures2, COLOR textures3) {
    return unit == 0u ? textures0 : unit == 1u ? textures1 : unit == 2u ? textures2 : textures3;
}

// what fragment lighting leaves in the primary and secondary colors
void shade(COLOR textures0, COLOR textures1, COLOR textures2, COLOR textures3, out COLOR diffuse_out, out COLOR specular_out) {
    uint config = light_config.x;
    float length_q = length(in_quaternion);
    vec4 q = length_q > 0.0 ? in_quaternion / length_q : vec4(0.0, 0.0, 0.0, 1.0);

    uint shadow_word = light_config.w;
    COLOR shadow = keep(vec4(1.0));
    if ((shadow_word & 1u) != 0u) {
        shadow = pick((shadow_word >> 4) & 3u, textures0, textures1, textures2, textures3);
        if ((shadow_word & 0x100u) != 0u) {
            shadow = keep(vec4(1.0) - kept(shadow));
        }
    }

    vec3 surface_normal = vec3(0.0, 0.0, 1.0);
    vec3 surface_tangent = vec3(1.0, 0.0, 0.0);
    uint bump = light_config.z;
    uint bump_mode = bump & 3u;
    if (bump_mode == 1u) {
        surface_normal = kept(pick((bump >> 4) & 3u, textures0, textures1, textures2, textures3)).xyz * 2.0 - 1.0;
        if ((bump & 0x100u) != 0u) {
            surface_normal.z = sqrt(max(1.0 - dot(surface_normal.xy, surface_normal.xy), 0.0));
        }
    } else if (bump_mode == 2u) {
        surface_tangent = kept(pick((bump >> 4) & 3u, textures0, textures1, textures2, textures3)).xyz * 2.0 - 1.0;
    }
    vec3 normal = rotate(q, surface_normal);
    vec3 tangent = config == 8u ? rotate(q, surface_tangent) : surface_tangent;
    bool needs_half = (light_flags.w & 1u) != 0u;
    bool needs_view = (light_flags.w & 2u) != 0u;
    vec3 view = in_view.xyz;
    vec3 norm_view = needs_view ? normalize(view) : vec3(0.0);

    COLOR diffuse_kept = keep(vec4(0.0, 0.0, 0.0, 1.0));
    COLOR specular_kept = diffuse_kept;
    uint count = light_config.y;
    for (uint slot = 0u; slot < count; slot++) {
        uint flags = lights[slot].flags.x;
        uint number = lights[slot].flags.y;
        bool two_sided = (flags & 2u) != 0u;
        vec3 light_vector = (flags & 1u) != 0u ? lights[slot].direction.xyz : normalize(lights[slot].position.xyz + view);
        vec3 half_vector = vec3(0.0);
        vec3 half_unit = vec3(0.0);
        if (needs_half) {
            half_vector = norm_view + light_vector;
            half_unit = normalize(half_vector);
        }

        float distance = 1.0;
        if ((flags & 16u) != 0u) {
            vec3 offset = -view - lights[slot].position.xyz;
            float place = clamp(lights[slot].distance.y * length(offset) + lights[slot].distance.x, 0.0, 1.0);
            float entry = clamp(floor(place * 256.0), 0.0, 255.0);
            distance = lookup(DISTANCE + number, uint(entry), place * 256.0 - entry);
        }

        float values[7];
        for (uint i = 0u; i < 7u; i++) {
            values[i] = 1.0;
            uvec4 l = lookups[i];
            if (l.x == 0u || (i == 6u && (flags & 32u) == 0u)) {
                continue;
            }
            float result = 0.0;
            switch (l.y) {
                case 0u: result = dot(normal, half_unit); break;
                case 1u: result = dot(norm_view, half_unit); break;
                case 2u: result = dot(normal, norm_view); break;
                case 3u: result = dot(light_vector, normal); break;
                case 4u: result = dot(light_vector, lights[slot].spot.xyz); break;
                case 5u:
                    if (config == 8u) {
                        float along = dot(normal, half_unit);
                        result = dot(half_unit - normal * along, tangent);
                    }
                    break;
                default: break;
            }
            uint entry;
            float delta;
            if (l.z != 0u) {
                result = two_sided ? abs(result) : max(result, 0.0);
                float e = clamp(floor(result * 256.0), 0.0, 255.0);
                entry = uint(e);
                delta = result * 256.0 - e;
            } else {
                // the signed index wraps into the upper half of the table
                float e = clamp(floor(result * 128.0), -128.0, 127.0);
                entry = uint(int(e)) & 0xFFu;
                delta = result * 128.0 - e;
            }
            uint table = i == 0u ? DISTRIBUTION0
                : i == 1u ? DISTRIBUTION1
                : i == 2u ? FRESNEL
                : i == 3u ? REFLECT_RED
                : i == 4u ? REFLECT_GREEN
                : i == 5u ? REFLECT_BLUE
                : SPOTLIGHT + number;
            values[i] = uintBitsToFloat(l.w) * lookup(table, entry, delta);
        }

        float spot = values[6];
        float red = values[3];
        vec3 reflect_color = vec3(red, lookups[4].x != 0u ? values[4] : red, lookups[5].x != 0u ? values[5] : red);
        vec3 specular0 = lights[slot].specular0.rgb * values[0];
        vec3 specular1 = values[1] * reflect_color * lights[slot].specular1.rgb;

        precise vec4 diffuse_sum = kept(diffuse_kept);
        precise vec4 specular_sum = kept(specular_kept);
        // only the last light applies fresnel
        if (slot == count - 1u && lookups[2].x != 0u) {
            if (light_flags.x != 0u) {
                diffuse_sum.a = values[2];
            }
            if (light_flags.y != 0u) {
                specular_sum.a = values[2];
            }
        }

        float facing = dot(light_vector, normal);
        facing = two_sided ? abs(facing) : max(facing, 0.0);
        float highlights = light_flags.z != 0u && facing == 0.0 ? 0.0 : 1.0;
        if ((flags & 12u) != 0u) {
            float length2 = dot(half_vector, half_vector);
            float factor = length2 == 0.0 ? 0.0 : min(facing / length2, 1.0);
            if ((flags & 4u) != 0u) {
                specular0 *= factor;
            }
            if ((flags & 8u) != 0u) {
                specular1 *= factor;
            }
        }

        bool shadowed = (flags & 64u) != 0u && (shadow_word & 1u) != 0u;
        vec3 shadow_primary = shadowed && (shadow_word & 0x200u) != 0u ? kept(shadow).rgb : vec3(1.0);
        vec3 shadow_secondary = shadowed && (shadow_word & 0x400u) != 0u ? kept(shadow).rgb : vec3(1.0);
        vec3 diffuse = (lights[slot].diffuse.rgb * facing + lights[slot].ambient.rgb) * distance * spot;
        vec3 specular = (specular0 + specular1) * highlights * distance * spot;
        diffuse_sum.rgb += diffuse * shadow_primary;
        specular_sum.rgb += specular * shadow_secondary;
        diffuse_kept = keep(diffuse_sum);
        specular_kept = keep(specular_sum);
    }

    precise vec4 diffuse_sum = kept(diffuse_kept);
    precise vec4 specular_sum = kept(specular_kept);
    if ((shadow_word & 0x800u) != 0u) {
        if (light_flags.x != 0u) {
            diffuse_sum.a *= kept(shadow).a;
        }
        if (light_flags.y != 0u) {
            specular_sum.a *= kept(shadow).a;
        }
    }
    diffuse_sum.rgb += global_ambient.rgb;
    diffuse_out = keep(vec4(quantize(diffuse_sum.r), quantize(diffuse_sum.g), quantize(diffuse_sum.b), quantize(diffuse_sum.a)));
    specular_out = keep(vec4(quantize(specular_sum.r), quantize(specular_sum.g), quantize(specular_sum.b), quantize(specular_sum.a)));
}
#endif
#endif

#if WITH_DYNAMIC
precise vec3 color_operand(vec4 s, uint operand) {
    switch (operand) {
        case 0x1u: return vec3(1.0) - s.rgb;
        case 0x2u: return vec3(s.a);
        case 0x3u: return vec3(1.0 - s.a);
        case 0x4u: return vec3(s.r);
        case 0x5u: return vec3(1.0 - s.r);
        case 0x8u: return vec3(s.g);
        case 0x9u: return vec3(1.0 - s.g);
        case 0xCu: return vec3(s.b);
        case 0xDu: return vec3(1.0 - s.b);
        default: return s.rgb;
    }
}

precise float alpha_operand(vec4 s, uint operand) {
    switch (operand) {
        case 0x0u: return s.a;
        case 0x1u: return 1.0 - s.a;
        case 0x2u: return s.r;
        case 0x3u: return 1.0 - s.r;
        case 0x4u: return s.g;
        case 0x5u: return 1.0 - s.g;
        case 0x6u: return s.b;
        default: return 1.0 - s.b;
    }
}

// the operations' results are precise, so the driver fuses no multiply
// into an add, which it would do one way where it knows the operation and
// another where the generic shader does not, rounding differently
vec3 combine_rgb(uint op, vec3 a, vec3 b, vec3 c) {
    precise vec3 result;
    switch (op) {
        case 0u: result = a; break;
        case 1u: result = a * b; break;
        case 2u: result = min(a + b, vec3(1.0)); break;
        case 3u: result = clamp(a + b - 0.5, 0.0, 1.0); break;
        case 4u: result = a * c + b * (vec3(1.0) - c); break;
        case 5u: result = max(a - b, vec3(0.0)); break;
        case 6u:
        case 7u: {
            // both inputs are signed values packed into 0..1
            float d = clamp(dot(a * 2.0 - 1.0, b * 2.0 - 1.0), 0.0, 1.0);
            result = vec3(d);
            break;
        }
        case 8u: result = min(a * b + c, vec3(1.0)); break;
        default: result = min(a + b, vec3(1.0)) * c; break;
    }
    return result;
}

float combine_alpha(uint op, float a, float b, float c) {
    precise float result;
    switch (op) {
        case 0u: result = a; break;
        case 1u: result = a * b; break;
        case 2u: result = min(a + b, 1.0); break;
        case 3u: result = clamp(a + b - 0.5, 0.0, 1.0); break;
        case 4u: result = a * c + b * (1.0 - c); break;
        case 5u: result = max(a - b, 0.0); break;
        case 6u:
        case 7u: result = a; break;
        case 8u: result = min(a * b + c, 1.0); break;
        default: result = min(a + b, 1.0) * c; break;
    }
    return result;
}

uint operation(uint raw) {
    uint op = raw & 0xFu;
    return op > 9u ? 9u : op;
}

float scale_factor(uint raw) {
    uint s = raw & 3u;
    return s == 1u ? 2.0 : s == 2u ? 4.0 : 1.0;
}
#endif

#if WITH_DYNAMIC
bool compare(uint function, float value, float reference) {
    switch (function) {
        case 0u: return false;
        case 1u: return true;
        case 2u: return value == reference;
        case 3u: return value != reference;
        case 4u: return value < reference;
        case 5u: return value <= reference;
        case 6u: return value > reference;
        default: return value >= reference;
    }
}
#endif

#if WITH_DYNAMIC
// a source's value for a combiner stage
COLOR source_value(uint s, COLOR primary, COLOR fragment_primary, COLOR fragment_secondary, COLOR textures0, COLOR textures1, COLOR textures2, COLOR textures3, COLOR previous, COLOR held, COLOR constant) {
    switch (s) {
        case 0x0u: return primary;
        case 0x1u: return fragment_primary;
        case 0x2u: return fragment_secondary;
        case 0x3u: return textures0;
        case 0x4u: return textures1;
        case 0x5u: return textures2;
        case 0x6u: return textures3;
        case 0xDu: return held;
        case 0xEu: return constant;
        default: return previous;
    }
}

// one combiner stage by its source, operand, combiner and scale registers
void combine_stage(
    uint stage, uint update,
    COLOR primary, COLOR fragment_primary, COLOR fragment_secondary, COLOR textures0, COLOR textures1, COLOR textures2, COLOR textures3,
    inout COLOR previous, inout COLOR held, inout COLOR next_buffer
) {
    uint source = tev[stage * 2u].x & 0x0FFF0FFFu;
    uint operand = tev[stage * 2u].y & 0x00777FFFu;
    uint combiner = tev[stage * 2u].z & 0x000F000Fu;
    uint scale = tev[stage * 2u + 1u].x & 0x00030003u;
    // a stage handing the previous color on as it is changes nothing, as
    // the color is between 0 and 1 already. titles leave most stages so
    bool passes = (source & 0x000F000Fu) == 0x000F000Fu && (operand & 0x700Fu) == 0u
        && (combiner & 0x000F000Fu) == 0u && scale == 0u;
    if (!passes) {
        COLOR constant = keep(colors[stage]);
        COLOR rgb_in[3];
        COLOR alpha_in[3];
        for (uint i = 0u; i < 3u; i++) {
            rgb_in[i] = source_value((source >> (i * 4u)) & 0xFu, primary, fragment_primary, fragment_secondary, textures0, textures1, textures2, textures3, previous, held, constant);
            alpha_in[i] = source_value((source >> (16u + i * 4u)) & 0xFu, primary, fragment_primary, fragment_secondary, textures0, textures1, textures2, textures3, previous, held, constant);
        }
        uint color_op = operation(combiner);
        uint alpha_op = operation(combiner >> 16);
        vec3 rgb = combine_rgb(
            color_op,
            color_operand(kept(rgb_in[0]), operand & 0xFu),
            color_operand(kept(rgb_in[1]), (operand >> 4) & 0xFu),
            color_operand(kept(rgb_in[2]), (operand >> 8) & 0xFu)
        );
        float alpha = color_op == 7u
            ? rgb.r
            : combine_alpha(
                alpha_op,
                alpha_operand(kept(alpha_in[0]), (operand >> 12) & 0x7u),
                alpha_operand(kept(alpha_in[1]), (operand >> 16) & 0x7u),
                alpha_operand(kept(alpha_in[2]), (operand >> 20) & 0x7u)
            );
        precise vec4 scaled = clamp(vec4(rgb * scale_factor(scale), alpha * scale_factor(scale >> 16)), 0.0, 1.0);
        previous = keep(scaled);
    }

    held = next_buffer;
    if (stage < 4u) {
        if ((update & (0x100u << stage)) != 0u) {
            next_buffer = keep(vec4(kept(previous).rgb, kept(next_buffer).a));
        }
        if ((update & (0x1000u << stage)) != 0u) {
            next_buffer = keep(vec4(kept(next_buffer).rgb, kept(previous).a));
        }
    }
}
#endif

#if WITH_SHADOW
// a shadow map's word keeps a depth in its top 24 bits, the light let
// through in front of it in its low 8 (alpha): none where the depth is at
// or in front of z
float shadow_texel(ivec2 at, highp uint z) {
    if (any(lessThan(at, ivec2(0))) || any(greaterThanEqual(at, textureSize(texture0, 0)))) {
        return 1.0;
    }
    uvec4 bytes = uvec4(texelFetch(texture0, at, 0) * 255.0 + 0.5);
    highp uint depth = bytes.r << 16 | bytes.g << 8 | bytes.b;
    return depth <= z ? 0.0 : float(bytes.a) / 255.0;
}

// the light at uv, the four texels nearest compared with w's depth and
// blended. unit 0's shadow register, bit 0 leaves uv undivided by w, the
// rest a bias taken off the depth
float shadow(highp vec2 uv, highp float w) {
    uint config = fog.y;
    if ((config & 1u) == 0u) {
        uv /= w;
    }
    highp uint z = uint(max(0, int(min(abs(w), 1.0) * 16777215.0) - int(config & 0xFFFFFEu)));
    bool in_place = (TEXTURE_CONFIG & 0x10000u) != 0u;
    highp vec2 at = vec2(textureSize(texture0, 0)) * vec2(uv.x, in_place ? uv.y : 1.0 - uv.y) - 0.5;
    highp vec2 low = floor(at);
    vec2 f = at - low;
    ivec2 i = ivec2(low);
    return mix(mix(shadow_texel(i, z), shadow_texel(i + ivec2(1, 0), z), f.x), mix(shadow_texel(i + ivec2(0, 1), z), shadow_texel(i + ivec2(1, 1), z), f.x), f.y);
}
#endif

#if WITH_DEPTH_READ
#if WITH_DEPTH
// what the GPU shaded maps z/w itself, which the clipper got exactly.
// precise as the combiners are. built so only for a w-buffer and for a
// depth map the viewport can't hold, the rest leave depth to the
// rasterizer, which lets the GPU skip what is hidden before shading it
highp float fragment_depth() {
    precise float depth = in_depth;
    uint depth_mode = DYNAMIC != 0u ? flags.x : DEPTH_MODE;
    if ((depth_mode & 2u) != 0u) {
        depth = -gl_FragCoord.z * uintBitsToFloat(flags.z) + uintBitsToFloat(flags.w);
    }
    if ((depth_mode & 1u) != 0u) {
        depth /= gl_FragCoord.w;
    }
    return clamp(depth, 0.0, 1.0);
}
#else
// the viewport mapped the depth as the PICA does
highp float fragment_depth() {
    return gl_FragCoord.z;
}
#endif
#endif

#if WITH_SHADOW_WRITE
// a shadow map keeps the nearest depth, and where something nearer lets
// light through, the least light let through, dimmed by how far in front
// of the depth it is
// the image holds the word as the color's bytes in memory order, reversed
highp uint swapped(highp uint word) {
    return word << 24 | (word & 0xFF00u) << 8 | (word >> 8) & 0xFF00u | word >> 24;
}

void shadow_write(uint light) {
    highp uint depth = uint(fragment_depth() * 16777215.0);
    ivec2 at = ivec2(gl_FragCoord.xy);
    highp uint old = imageLoad(shadow_map, at).x;
    for (int tries = 0; tries < 64; tries++) {
        highp uint word = swapped(old);
        highp uint kept = word >> 8;
        if (depth >= kept) {
            return;
        }
        highp uint next = depth << 8 | (word & 0xFFu);
        if (light != 0u) {
            highp float through = float(light) / (uintBitsToFloat(fog.z) + uintBitsToFloat(fog.w) * float(depth) / float(kept));
            uint dimmed = uint(clamp(through, 0.0, 255.0));
            if (dimmed >= (word & 0xFFu)) {
                return;
            }
            next = word & 0xFFFFFF00u | dimmed;
        }
        highp uint seen = imageAtomicCompSwap(shadow_map, at, old, swapped(next));
        if (seen == old) {
            return;
        }
        old = seen;
    }
}
#endif

void main() {
#if WITH_DYNAMIC
    COLOR primary = keep(clamp(in_color, 0.0, 1.0));
    // the units the configuration turns on, unit 2 can read coordinate
    // set 1 instead of its own
    uint texture_config = misc.w & 0x2307u;
    COLOR textures0 = keep(vec4(0.0, 0.0, 0.0, 1.0));
    COLOR textures1 = textures0;
    COLOR textures2 = textures0;
    COLOR textures3 = textures0;
    if ((texture_config & 1u) != 0u) {
        // a projected unit 0 divides its coordinates by set 0's w
        bool projected = ((units[0].x >> 28) & 7u) == 3u;
        textures0 = sample_unit(0u, projected ? in_texcoords01.xy / in_view.w : in_texcoords01.xy);
    }
    if ((texture_config & 2u) != 0u) {
        textures1 = sample_unit(1u, in_texcoords01.zw);
    }
    if ((texture_config & 4u) != 0u) {
        textures2 = sample_unit(2u, (texture_config & (1u << 13)) != 0u ? in_texcoords01.zw : in_texcoord2);
    }
#if WITH_PROCTEX
    uint set = min((texture_config >> 8) & 3u, 2u);
    textures3 = keep(procedural(set == 0u ? in_texcoords01.xy : (set == 1u ? in_texcoords01.zw : in_texcoord2)));
#endif

    // without fragment lighting both are zero: Xenoblade's glow blends
    // towards red by the primary one
    COLOR fragment_primary = keep(vec4(0.0));
    COLOR fragment_secondary = fragment_primary;
#if WITH_LIGHTING
    shade(textures0, textures1, textures2, textures3, fragment_primary, fragment_secondary);
#endif

    COLOR combined = primary;
    // the buffer lags a stage behind, the first stage reads zero, the second
    // the configured buffer color
    COLOR held = keep(vec4(0.0));
    COLOR next_buffer = keep(colors[6]);
    // in a loop: the stage with all its cases is built once rather than six
    // times over, which took Mali seconds a program
    for (uint stage = 0u; stage < 6u; stage++) {
        combine_stage(stage, misc.x & 0xFF00u, primary, fragment_primary, fragment_secondary, textures0, textures1, textures2, textures3, combined, held, next_buffer);
    }
    vec4 previous = kept(combined);
#else
    combination();
#endif

    // the color leaves as whole bytes, the way the software path truncates.
    // precise, as everything from the operands on is, or where the driver
    // knows the operands it works 1 - a times 255 out as 255 - 255a, which
    // rounds to the other side of a byte
    precise vec4 color = floor(previous * 255.0);
#if WITH_ALPHA_TEST
#if WITH_DYNAMIC
    if ((misc.z & 1u) != 0u && !compare((misc.z >> 4) & 7u, color.a, reference.x)) {
        discard;
    }
#else
    alpha_test();
#endif
#endif
#if WITH_SHADOW_WRITE
    shadow_write(uint(color.g));
    return;
#endif
    // the fog, by the fragment's depth through its table, the table's factor
    // of the color and the rest of the fog's, which the alpha test came
    // before. 5 turns it on, 7 is gas
    // known when built, as the rest of the update register, so programs
    // without it leave it and its table out
#if WITH_FOG
    uint fog_mode = DYNAMIC != 0u ? misc.x : UPDATE;
    if ((fog_mode & 7u) == 5u) {
        float depth = fragment_depth();
        precise float index = ((fog_mode & 0x10000u) != 0u ? 1.0 - depth : depth) * 128.0;
        precise float entry = clamp(floor(index), 0.0, 127.0);
        vec2 lookup = tables[FOG_TABLE + uint(entry)];
        precise float factor = clamp(lookup.x + lookup.y * (index - entry), 0.0, 1.0);
        vec3 fog_color = vec3(fog.x & 0xFFu, (fog.x >> 8) & 0xFFu, (fog.x >> 16) & 0xFFu);
        color.rgb = floor(factor * color.rgb + (1.0 - factor) * fog_color);
    }
#endif
    precise vec4 written = color / 255.0;
    // what nothing reads leaves as zero
#if WITH_NO_COLOR
    written.rgb = vec3(0.0);
#endif
#if WITH_NO_ALPHA
    written.a = 0.0;
#endif
    out_color = written;

#if WITH_DEPTH
    gl_FragDepth = fragment_depth();
#endif
}
