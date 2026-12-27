#version 330

#include <minecraft:dynamictransforms.glsl>

uniform sampler2D FaceSprite;
uniform sampler2D FaceLight;

in vec2 texCoord0;
in vec4 vertexColor;

out vec4 fragColor;

// The vertex colour's alpha holds the light: sky light times 16 and block light.
void main() {
    vec4 color = texture(FaceSprite, texCoord0);
    if (color.a < 0.1) {
        discard;
    }
    int light = int(vertexColor.a * 255.0 + 0.5);
    vec2 at = (vec2(light & 15, light >> 4) + 0.5) / 16.0;
    color.rgb *= vertexColor.rgb * texture(FaceLight, at).rgb;
    fragColor = color * ColorModulator;
}
