// Spheres and cylinders drawn as impostors: a proxy shape is rasterised, and the fragment shader
// intersects the view ray with the exact surface. Everything is computed in view space, where the
// camera is at the origin.

struct Uniforms {
    view: mat4x4<f32>,
    projection: mat4x4<f32>,
    // How far along its mode each atom is now: positions are r + displacement * mode.
    displacement: f32,
    // Bonds longer than this are not drawn: across a periodic cell they join wrapped atoms.
    // Zero for no limit.
    max_bond_length: f32,
    // Shaft radius, head radius, head length and the length of the longest arrow, in angstroms.
    arrow: vec4<f32>,
    arrow_color: vec4<f32>,
    // Screen-space light position on a unit disk, ambient intensity and gloss.
    light: vec4<f32>,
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

fn light_direction() -> vec3<f32> {
    return vec3<f32>(u.light.xy, sqrt(max(1.0 - dot(u.light.xy, u.light.xy), 0.0)));
}

fn shade(color: vec3<f32>, normal: vec3<f32>, ray: vec3<f32>) -> vec3<f32> {
    let light = light_direction();
    let half_vector = normalize(light - ray);
    let diffuse = max(dot(normal, light), 0.0);
    let specular = pow(max(dot(normal, half_vector), 0.0), 60.0);
    let rim = pow(1.0 - max(-dot(normal, ray), 0.0), 3.0);
    let ambient = u.light.z;
    let illumination = mix(diffuse - rim / 6.0, 1.0, ambient);
    return color * illumination + vec3<f32>(u.light.w * specular);
}

fn parallel_view() -> bool {
    return u.projection[3][3] > 0.5;
}

fn view_ray(position: vec3<f32>) -> vec3<f32> {
    return select(normalize(position), vec3<f32>(0.0, 0.0, -1.0), parallel_view());
}

fn view_origin(position: vec3<f32>) -> vec3<f32> {
    return select(vec3<f32>(0.0), vec3<f32>(position.xy, 0.0), parallel_view());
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
    return sphere_vertex(vertex, position, radius, color);
}

@vertex
fn vs_sphere_vibrating(
    @builtin(vertex_index) vertex: u32,
    @location(0) position: vec3<f32>,
    @location(1) radius: f32,
    @location(2) color: vec4<f32>,
    @location(3) mode: vec3<f32>,
) -> SphereVarying {
    return sphere_vertex(vertex, position + u.displacement * mode, radius, color);
}

fn sphere_vertex(vertex: u32, position: vec3<f32>, radius: f32, color: vec4<f32>) -> SphereVarying {
    let corner = vec2<f32>(f32(vertex & 1u), f32((vertex >> 1u) & 1u)) * 2.0 - 1.0;
    let center = (u.view * vec4<f32>(position, 1.0)).xyz;

    // A quad through the centre, facing the camera, large enough for the perspective silhouette.
    let distance2 = dot(center, center);
    let silhouette = sqrt(distance2 / max(distance2 - radius * radius, 1e-4 * distance2));
    let forward = view_ray(center);
    let right = perpendicular(forward);
    let up = cross(right, forward);
    let offset = (right * corner.x + up * corner.y) * radius * select(silhouette, 1.0, parallel_view()) * 1.1;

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
    let ray = view_ray(in.view_position);
    let origin = view_origin(in.view_position);
    let to_center = in.center - origin;
    let along = dot(ray, to_center);
    let offset = to_center - ray * along;
    let closest2 = dot(offset, offset);
    let alpha = edge_alpha(sqrt(closest2) / in.radius);
    if alpha <= 0.0 {
        discard;
    }

    let t = along - sqrt(max(in.radius * in.radius - closest2, 0.0));
    let hit = origin + ray * t;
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
    @location(5) @interpolate(flat) radius: f32,
};

@vertex
fn vs_bond(
    @builtin(vertex_index) vertex: u32,
    @location(0) a: vec3<f32>,
    @location(1) b: vec3<f32>,
    @location(2) color_a: vec4<f32>,
    @location(3) color_b: vec4<f32>,
    @location(6) radius: f32,
) -> BondVarying {
    return bond_vertex(vertex, a, b, color_a, color_b, radius);
}

@vertex
fn vs_bond_vibrating(
    @builtin(vertex_index) vertex: u32,
    @location(0) a: vec3<f32>,
    @location(1) b: vec3<f32>,
    @location(2) color_a: vec4<f32>,
    @location(3) color_b: vec4<f32>,
    @location(4) mode_a: vec3<f32>,
    @location(5) mode_b: vec3<f32>,
    @location(6) radius: f32,
) -> BondVarying {
    let d = u.displacement;
    return bond_vertex(vertex, a + d * mode_a, b + d * mode_b, color_a, color_b, radius);
}

fn bond_vertex(
    vertex: u32,
    a: vec3<f32>,
    b: vec3<f32>,
    color_a: vec4<f32>,
    color_b: vec4<f32>,
    radius: f32,
) -> BondVarying {
    // A box around the cylinder, as a 14 vertex triangle strip. Unlike a quad it keeps covering the
    // cylinder when the bond points at the camera.
    let bit = 1u << vertex;
    let corner = vec3<f32>(
        f32((0x287au & bit) != 0u) * 2.0 - 1.0,
        f32((0x02afu & bit) != 0u) * 2.0 - 1.0,
        f32((0x31e3u & bit) != 0u),
    );

    if u.max_bond_length > 0.0 && distance(a, b) > u.max_bond_length {
        // Outside the clip volume, so nothing is drawn.
        var hidden: BondVarying;
        hidden.clip = vec4<f32>(2.0, 2.0, 2.0, 1.0);
        return hidden;
    }
    let start = (u.view * vec4<f32>(a, 1.0)).xyz;
    let end = (u.view * vec4<f32>(b, 1.0)).xyz;
    let axis = end - start;
    let direction = normalize(axis);
    let side = perpendicular(direction);
    let other_side = cross(direction, side);

    var out: BondVarying;
    out.view_position = start + axis * corner.z
        + (side * corner.x + other_side * corner.y) * radius * 1.1;
    out.clip = u.projection * vec4<f32>(out.view_position, 1.0);
    out.start = start;
    out.axis = axis;
    out.color_a = linear(color_a.rgb);
    out.color_b = linear(color_b.rgb);
    out.radius = radius;
    return out;
}

@fragment
fn fs_bond(in: BondVarying) -> Fragment {
    let ray = view_ray(in.view_position);
    let length = sqrt(dot(in.axis, in.axis));
    let direction = in.axis / length;

    // The ray relative to the axis: |origin + t * ray|^2 - radius^2 = 0 after removing the component
    // along the axis, with a quadratic a t^2 + 2 b t + c.
    let origin = view_origin(in.view_position) - in.start;
    let ray_along = dot(direction, ray);
    let origin_along = dot(direction, origin);
    let perpendicular_ray = ray - direction * ray_along;
    let to_axis = origin - direction * origin_along;
    let a = max(dot(perpendicular_ray, perpendicular_ray), 1e-8);
    let t_mid = -dot(to_axis, perpendicular_ray) / a;
    let closest = to_axis + t_mid * perpendicular_ray;
    let closest2 = dot(closest, closest);

    let radius = in.radius;
    let alpha = edge_alpha(sqrt(closest2) / radius);
    if alpha <= 0.0 {
        discard;
    }

    let t = t_mid - sqrt(max((radius * radius - closest2) / a, 0.0));
    let height = origin_along + t * ray_along;
    if height < 0.0 || height > length {
        discard;
    }

    let hit = view_origin(in.view_position) + ray * t;
    let depth = fragment_depth(hit);
    if depth < 0.0 {
        discard;
    }

    let normal = normalize(origin + ray * t - direction * height);
    let color = select(in.color_b, in.color_a, height < length * 0.5);
    return Fragment(vec4<f32>(encoded(shade(color, normal, ray)), alpha), depth);
}

// Arrows along a normal mode are real meshes, not impostors: they are few, and multisampling then
// smooths their edges. One unit mesh is stretched per atom: `picks` chooses, for each vertex, the
// height (base, end of shaft, tip), the radius (axis, shaft, head) and the kind of normal (radial,
// down the axis, cone).

struct ArrowVarying {
    @builtin(position) clip: vec4<f32>,
    @location(0) view_position: vec3<f32>,
    @location(1) normal: vec3<f32>,
};

@vertex
fn vs_arrow(
    @location(0) ring: vec2<f32>,
    @location(1) picks: vec3<f32>,
    @location(2) start: vec3<f32>,
    @location(3) mode: vec3<f32>,
) -> ArrowVarying {
    let vector = mode * u.arrow.w;
    let length = max(sqrt(dot(vector, vector)), 1e-6);
    let direction = vector / length;
    // Short arrows get a smaller head rather than a head longer than the arrow.
    let shrink = min(1.0, 0.6 * length / u.arrow.z);
    let head_length = u.arrow.z * shrink;
    let head_radius = u.arrow.y * shrink;
    let shaft_radius = min(u.arrow.x, 0.6 * head_radius);

    let heights = vec3<f32>(0.0, length - head_length, length);
    let radii = vec3<f32>(0.0, shaft_radius, head_radius);
    let height = heights[u32(picks.x)];
    let radius = radii[u32(picks.y)];

    let side = perpendicular(direction);
    let other_side = cross(direction, side);
    let outward = side * ring.x + other_side * ring.y;
    let cone = normalize(outward * head_length + direction * head_radius);
    var normal = outward;
    if picks.z > 1.5 {
        normal = cone;
    } else if picks.z > 0.5 {
        normal = -direction;
    }

    let world = start + direction * height + outward * radius;
    var out: ArrowVarying;
    out.view_position = (u.view * vec4<f32>(world, 1.0)).xyz;
    out.clip = u.projection * vec4<f32>(out.view_position, 1.0);
    out.normal = (u.view * vec4<f32>(normal, 0.0)).xyz;
    return out;
}

@fragment
fn fs_arrow(in: ArrowVarying) -> @location(0) vec4<f32> {
    let ray = view_ray(in.view_position);
    var normal = normalize(in.normal);
    // Inside faces seen through a gap still get light.
    if dot(normal, ray) > 0.0 {
        normal = -normal;
    }
    return vec4<f32>(encoded(shade(linear(u.arrow_color.rgb), normal, ray)), 1.0);
}

struct SurfaceVarying {
    @builtin(position) clip:vec4<f32>,
    @location(0) normal:vec3<f32>,
    @location(1) color:vec4<f32>,
};
@vertex fn vs_surface(@location(0) p:vec3<f32>, @location(1) n:vec3<f32>, @location(3) color:vec4<f32>)->SurfaceVarying {
    var out:SurfaceVarying;
    out.clip=u.projection*u.view*vec4<f32>(p,1.);
    out.normal=(u.view*vec4<f32>(n,0.)).xyz;
    out.color=color;
    return out;
}
@fragment fn fs_surface(in:SurfaceVarying)->@location(0) vec4<f32> {
    // Two-sided surfaces use a softer fill to keep the opposite phase legible.
    let diffuse = abs(dot(normalize(in.normal), light_direction()));
    let shade = mix(diffuse, 1.0, mix(0.24, 1.0, u.light.z));
    return vec4<f32>(shade * in.color.rgb, in.color.a);
}
