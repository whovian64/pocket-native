#pragma parameter LINES "Line strength" 0.4 0.0 1.0 0.05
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
uniform float LINES;
// a dark line under each row, bright rows bleeding over it
void main() {
    vec3 color = COMPAT_TEXTURE(Texture, at).rgb;
    float wave = 0.5 - 0.5 * cos(6.2831853 * at.y * InputSize.y);
    float light = max(color.r, max(color.g, color.b));
    float lit = mix(1.0 - LINES * (1.0 - 0.5 * light), 1.0, wave);
    FragColor = vec4(min(color * lit * (1.0 + LINES * 0.35), 1.0), 1.0);
}
#endif
