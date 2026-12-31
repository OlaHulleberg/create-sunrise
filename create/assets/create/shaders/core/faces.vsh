#version 330

#include <minecraft:dynamictransforms.glsl>
#include <minecraft:projection.glsl>

layout(std140) uniform FaceFrame {
    vec4 Rows[3];
};

in vec3 Position;
in vec2 UV0;
in vec4 Color;

out vec2 texCoord0;
out vec4 vertexColor;

void main() {
    vec4 at = vec4(Position, 1.0);
    vec3 seen = vec3(dot(Rows[0], at), dot(Rows[1], at), dot(Rows[2], at));
    gl_Position = ProjMat * ModelViewMat * vec4(seen, 1.0);
    texCoord0 = UV0;
    vertexColor = Color;
}
