// Spheres and cylinders drawn as impostors: a proxy shape is rasterised, and the fragment shader
// intersects the view ray with the exact surface. Everything is computed in view space, where the
// camera is at the origin.

struct Uniforms {
    view: mat4x4<f32>,
    projection: mat4x4<f32>,
    bond_radius: f32,
};

@group(0) @binding(0) var<uniform> u: Uniforms;

struct Fragment {
    @location(0) color: vec4<f32>,
    @builtin(frag_depth) depth: f32,
};

fn linear(srgb: vec3<f32>) -> vec3<f32> {
    return pow(srgb, vec3<f32>(2.2));
}

fn encoded(color: vec3<f32>) -> vec3<f32> {
    return pow(max(color, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2));
}

fn shade(color: vec3<f32>, normal: vec3<f32>, ray: vec3<f32>) -> vec3<f32> {
    let light = normalize(vec3<f32>(-0.4, 0.6, 0.7));
    let half_vector = normalize(light - ray);
    let diffuse = max(dot(normal, light), 0.0);
    let specular = pow(max(dot(normal, half_vector), 0.0), 60.0);
    let rim = pow(1.0 - max(-dot(normal, ray), 0.0), 3.0);
    return color * (0.28 + 0.72 * diffuse - 0.12 * rim) + vec3<f32>(0.3 * specular);
}

fn fragment_depth(view_position: vec3<f32>) -> f32 {
    let clip = u.projection * vec4<f32>(view_position, 1.0);
    return clip.z / clip.w;
}

// Coverage of an edge at normalised distance `q`, where 1 is the silhouette. With alpha to coverage
// this antialiases the edge, which multisampling alone does not do for a shader-computed shape.
fn edge_alpha(q: f32) -> f32 {
    return clamp((1.0 - q) / max(fwidth(q), 1e-5) + 0.5, 0.0, 1.0);
}

fn perpendicular(direction: vec3<f32>) -> vec3<f32> {
    let helper = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(direction.y) > 0.9);
    return normalize(cross(direction, helper));
}

struct SphereVarying {
    @builtin(position) clip: vec4<f32>,
    @location(0) view_position: vec3<f32>,
    @location(1) center: vec3<f32>,
    @location(2) radius: f32,
    @location(3) color: vec3<f32>,
};

@vertex
fn vs_sphere(
    @builtin(vertex_index) vertex: u32,
    @location(0) position: vec3<f32>,
    @location(1) radius: f32,
    @location(2) color: vec4<f32>,
) -> SphereVarying {
    let corner = vec2<f32>(f32(vertex & 1u), f32((vertex >> 1u) & 1u)) * 2.0 - 1.0;
    let center = (u.view * vec4<f32>(position, 1.0)).xyz;

    // A quad through the centre, facing the camera, large enough for the perspective silhouette.
    let distance2 = dot(center, center);
    let silhouette = sqrt(distance2 / max(distance2 - radius * radius, 1e-4 * distance2));
    let forward = normalize(center);
    let right = perpendicular(forward);
    let up = cross(right, forward);
    let offset = (right * corner.x + up * corner.y) * radius * silhouette * 1.1;

    var out: SphereVarying;
    out.view_position = center + offset;
    out.clip = u.projection * vec4<f32>(out.view_position, 1.0);
    out.center = center;
    out.radius = radius;
    out.color = linear(color.rgb);
    return out;
}

@fragment
fn fs_sphere(in: SphereVarying) -> Fragment {
    let ray = normalize(in.view_position);
    let along = dot(ray, in.center);
    let center2 = dot(in.center, in.center);
    let closest2 = max(center2 - along * along, 0.0);
    let alpha = edge_alpha(sqrt(closest2) / in.radius);
    if alpha <= 0.0 {
        discard;
    }

    let t = along - sqrt(max(in.radius * in.radius - closest2, 0.0));
    let hit = ray * t;
    let depth = fragment_depth(hit);
    if depth < 0.0 {
        discard;
    }

    let normal = normalize(hit - in.center);
    return Fragment(vec4<f32>(encoded(shade(in.color, normal, ray)), alpha), depth);
}

struct BondVarying {
    @builtin(position) clip: vec4<f32>,
    @location(0) view_position: vec3<f32>,
    @location(1) start: vec3<f32>,
    @location(2) axis: vec3<f32>,
    @location(3) color_a: vec3<f32>,
    @location(4) color_b: vec3<f32>,
};

@vertex
fn vs_bond(
    @builtin(vertex_index) vertex: u32,
    @location(0) a: vec3<f32>,
    @location(1) b: vec3<f32>,
    @location(2) color_a: vec4<f32>,
    @location(3) color_b: vec4<f32>,
) -> BondVarying {
    // A box around the cylinder, as a 14 vertex triangle strip. Unlike a quad it keeps covering the
    // cylinder when the bond points at the camera.
    let bit = 1u << vertex;
    let corner = vec3<f32>(
        f32((0x287au & bit) != 0u) * 2.0 - 1.0,
        f32((0x02afu & bit) != 0u) * 2.0 - 1.0,
        f32((0x31e3u & bit) != 0u),
    );

    let start = (u.view * vec4<f32>(a, 1.0)).xyz;
    let end = (u.view * vec4<f32>(b, 1.0)).xyz;
    let axis = end - start;
    let direction = normalize(axis);
    let side = perpendicular(direction);
    let other_side = cross(direction, side);

    var out: BondVarying;
    out.view_position = start + axis * corner.z
        + (side * corner.x + other_side * corner.y) * u.bond_radius * 1.1;
    out.clip = u.projection * vec4<f32>(out.view_position, 1.0);
    out.start = start;
    out.axis = axis;
    out.color_a = linear(color_a.rgb);
    out.color_b = linear(color_b.rgb);
    return out;
}

@fragment
fn fs_bond(in: BondVarying) -> Fragment {
    let ray = normalize(in.view_position);
    let length = sqrt(dot(in.axis, in.axis));
    let direction = in.axis / length;

    // The ray relative to the axis: |origin + t * ray|^2 - radius^2 = 0 after removing the component
    // along the axis, with a quadratic a t^2 + 2 b t + c.
    let origin = -in.start;
    let ray_along = dot(direction, ray);
    let origin_along = dot(direction, origin);
    let a = max(1.0 - ray_along * ray_along, 1e-6);
    let b = dot(origin, ray) - origin_along * ray_along;
    let distance2 = dot(origin, origin) - origin_along * origin_along;
    let closest2 = max(distance2 - b * b / a, 0.0);

    let radius = u.bond_radius;
    let alpha = edge_alpha(sqrt(closest2) / radius);
    if alpha <= 0.0 {
        discard;
    }

    let c = distance2 - radius * radius;
    let t = (-b - sqrt(max(b * b - a * c, 0.0))) / a;
    let height = origin_along + t * ray_along;
    if height < 0.0 || height > length {
        discard;
    }

    let hit = ray * t;
    let depth = fragment_depth(hit);
    if depth < 0.0 {
        discard;
    }

    let normal = normalize(origin + ray * t - direction * height);
    let color = select(in.color_b, in.color_a, height < length * 0.5);
    return Fragment(vec4<f32>(encoded(shade(color, normal, ray)), alpha), depth);
}
