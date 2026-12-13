#pragma parameter GRID "Grid strength" 0.35 0.0 1.0 0.05
#if defined(VERTEX)
#if __VERSION__ >= 130
#define COMPAT_VARYING out
#define COMPAT_ATTRIBUTE in
#else
#define COMPAT_VARYING varying
#define COMPAT_ATTRIBUTE attribute
#endif
COMPAT_ATTRIBUTE vec4 VertexCoord;
COMPAT_ATTRIBUTE vec4 TexCoord;
COMPAT_VARYING vec2 at;
uniform mat4 MVPMatrix;
void main() {
    gl_Position = MVPMatrix * VertexCoord;
    at = TexCoord.xy;
}
#elif defined(FRAGMENT)
#if __VERSION__ >= 130
#define COMPAT_VARYING in
#define COMPAT_TEXTURE texture
out vec4 FragColor;
#else
#define COMPAT_VARYING varying
#define COMPAT_TEXTURE texture2D
#define FragColor gl_FragColor
#endif
uniform vec2 InputSize;
uniform vec2 TextureSize;
uniform vec2 OutputSize;
uniform sampler2D Texture;
COMPAT_VARYING vec2 at;
uniform float GRID;
// the dark lines between the panel's pixels, a pixel of the display wide,
// each display pixel as dark as the part of it a line covers
void main() {
    vec3 color = COMPAT_TEXTURE(Texture, at).rgb;
    vec2 wide = InputSize / OutputSize;
    vec2 off = abs(fract(at * InputSize) - 0.5 * wide);
    vec2 open = min(min(off, 1.0 - off) / wide, 1.0);
    float lit = mix(1.0 - GRID, 1.0, open.x * open.y);
    FragColor = vec4(min(color * lit * (1.0 + GRID * 0.35), 1.0), 1.0);
}
#endif
