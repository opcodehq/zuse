//! glTF models for `s:model`: the default scene's meshes flattened to
//! world-space triangles with their normals, texture coordinates, and PBR
//! materials, plus the images those materials use.

use std::sync::Arc;

use crate::scene::{Material, TextureData, V3};

/// A parsed model, ready to place into a scene.
#[derive(Debug)]
pub struct Model {
    pub(crate) triangles: Vec<Triangle>,
    pub(crate) materials: Vec<ModelMaterial>,
    /// Encoded images (decoded, size-checked, only when drawn), indexed by
    /// `ModelMaterial::texture`.
    pub(crate) images: Vec<TextureData>,
    pub(crate) bounds: (V3, V3),
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Triangle {
    pub(crate) positions: [V3; 3],
    pub(crate) normals: Option<[V3; 3]>,
    pub(crate) uvs: Option<[[f32; 2]; 3]>,
    pub(crate) material: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct ModelMaterial {
    /// sRGB `0xRRGGBB` and alpha.
    pub(crate) rgb: u32,
    pub(crate) alpha: f32,
    pub(crate) texture: Option<usize>,
    pub(crate) material: Material,
    pub(crate) double_sided: bool,
}

/// Most triangles one model may bring.
const MAX_TRIANGLES: usize = 400_000;
/// Most node visits while walking the scene (instancing can repeat nodes;
/// a malformed file can loop).
const MAX_NODE_VISITS: usize = 100_000;

fn to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn rgb_of(linear: [f32; 3]) -> u32 {
    let channel = |c: f32| (to_srgb(c) * 255.0).round() as u32;
    channel(linear[0]) << 16 | channel(linear[1]) << 8 | channel(linear[2])
}

type Mat4 = [[f32; 4]; 4];

fn multiply(a: &Mat4, b: &Mat4) -> Mat4 {
    // Column-major, as glTF stores them: (a * b)[col][row].
    let mut out = [[0.0; 4]; 4];
    for (col, out_col) in out.iter_mut().enumerate() {
        for (row, value) in out_col.iter_mut().enumerate() {
            *value = (0..4).map(|k| a[k][row] * b[col][k]).sum();
        }
    }
    out
}

fn transform_point(m: &Mat4, p: [f32; 3]) -> V3 {
    [
        m[0][0] * p[0] + m[1][0] * p[1] + m[2][0] * p[2] + m[3][0],
        m[0][1] * p[0] + m[1][1] * p[1] + m[2][1] * p[2] + m[3][1],
        m[0][2] * p[0] + m[1][2] * p[1] + m[2][2] * p[2] + m[3][2],
    ]
}

/// Normals transform by the matrix's linear part; uniform scales are by far
/// the common case, and the shading normal is renormalized anyway.
fn transform_normal(m: &Mat4, n: [f32; 3]) -> V3 {
    let v = [
        m[0][0] * n[0] + m[1][0] * n[1] + m[2][0] * n[2],
        m[0][1] * n[0] + m[1][1] * n[1] + m[2][1] * n[2],
        m[0][2] * n[0] + m[1][2] * n[1] + m[2][2] * n[2],
    ];
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-9);
    [v[0] / len, v[1] / len, v[2] / len]
}

impl Model {
    /// Parse a `.glb` or self-contained `.gltf` (buffers and images embedded
    /// or as data URIs; no external files).
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        // The glTF reader asserts on some malformed files rather than
        // erroring; a model is untrusted, so that's an error here too.
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            Self::parse_unguarded(bytes)
        }))
        .unwrap_or_else(|_| Err("not a usable glTF model: malformed accessors".into()))
    }

    fn parse_unguarded(bytes: &[u8]) -> Result<Self, String> {
        let unusable = |e: gltf::Error| format!("not a usable glTF model: {e}");
        let gltf = gltf::Gltf::from_slice(bytes).map_err(unusable)?;
        let document = gltf.document;
        // No base path: external files are refused, only embedded data loads.
        let buffers = gltf::import_buffers(&document, None, gltf.blob).map_err(unusable)?;
        // Images stay encoded: the renderer decodes them with the same size
        // limits as image assets (a small file can declare a huge image).
        let images = document
            .images()
            .map(|image| {
                let bytes: Vec<u8> = match image.source() {
                    gltf::image::Source::View { view, .. } => buffers
                        .get(view.buffer().index())
                        .and_then(|data| {
                            data.0
                                .get(view.offset()..view.offset().checked_add(view.length())?)
                        })
                        .map(<[u8]>::to_vec)
                        .unwrap_or_default(),
                    gltf::image::Source::Uri { uri, .. } => uri
                        .strip_prefix("data:")
                        .and_then(|rest| rest.split_once(";base64,"))
                        .and_then(|(_, data)| {
                            use base64::Engine as _;
                            base64::engine::general_purpose::STANDARD.decode(data).ok()
                        })
                        .unwrap_or_default(),
                };
                TextureData::Encoded(bytes.into())
            })
            .collect();
        let materials: Vec<ModelMaterial> = document
            .materials()
            .map(|m| {
                let pbr = m.pbr_metallic_roughness();
                let base = pbr.base_color_factor();
                let emissive = m.emissive_factor();
                let strength = m.emissive_strength().unwrap_or(1.0);
                let glow = emissive.iter().copied().fold(0.0f32, f32::max) * strength;
                let mut rgb = rgb_of([base[0], base[1], base[2]]);
                // An emitter whose base is dark shines its emissive color.
                if glow > 0.0 && base[0].max(base[1]).max(base[2]) < 0.05 {
                    rgb = rgb_of(emissive);
                }
                let glass = m
                    .transmission()
                    .map(|t| t.transmission_factor())
                    .unwrap_or(0.0);
                // OPAQUE ignores alpha, and MASK cuts rather than blends:
                // only BLEND materials are see-through.
                let alpha = match m.alpha_mode() {
                    gltf::material::AlphaMode::Blend => base[3],
                    gltf::material::AlphaMode::Opaque | gltf::material::AlphaMode::Mask => 1.0,
                };
                ModelMaterial {
                    rgb,
                    alpha,
                    texture: pbr
                        .base_color_texture()
                        .map(|info| info.texture().source().index()),
                    material: Material {
                        roughness: pbr.roughness_factor().clamp(0.02, 1.0),
                        metalness: pbr.metallic_factor().clamp(0.0, 1.0),
                        glow: (glow * 2.0).min(8.0),
                        glass,
                        ior: m.ior().unwrap_or(1.5),
                        dispersion: 0.0,
                    },
                    double_sided: m.double_sided(),
                }
            })
            .chain(std::iter::once(ModelMaterial {
                // Primitives without a material.
                rgb: 0xcccccc,
                alpha: 1.0,
                texture: None,
                material: Material::default(),
                double_sided: false,
            }))
            .collect();
        let default_material = materials.len() - 1;

        let mut model = Self {
            triangles: Vec::new(),
            materials,
            images,
            bounds: ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]),
        };
        let scene = document
            .default_scene()
            .or_else(|| document.scenes().next())
            .ok_or("the model has no scene")?;
        let identity: Mat4 = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        let mut stack: Vec<(gltf::Node, Mat4)> =
            scene.nodes().map(|node| (node, identity)).collect();
        let mut visits = 0;
        while let Some((node, parent)) = stack.pop() {
            visits += 1;
            if visits > MAX_NODE_VISITS {
                return Err("the model's node tree is too large (or loops)".into());
            }
            let world = multiply(&parent, &node.transform().matrix());
            if let Some(mesh) = node.mesh() {
                for primitive in mesh.primitives() {
                    if primitive.mode() != gltf::mesh::Mode::Triangles {
                        continue;
                    }
                    // Only read attributes of the shape their meaning needs.
                    use gltf::accessor::{DataType, Dimensions};
                    use gltf::mesh::Semantic;
                    let shaped =
                        |semantic: Semantic, dimensions: Dimensions, types: &[DataType]| {
                            primitive.get(&semantic).is_some_and(|a| {
                                a.dimensions() == dimensions && types.contains(&a.data_type())
                            })
                        };
                    if !shaped(Semantic::Positions, Dimensions::Vec3, &[DataType::F32])
                        || primitive.indices().is_some_and(|a| {
                            a.dimensions() != Dimensions::Scalar
                                || ![DataType::U8, DataType::U16, DataType::U32]
                                    .contains(&a.data_type())
                        })
                    {
                        continue;
                    }
                    let normals_ok = shaped(Semantic::Normals, Dimensions::Vec3, &[DataType::F32]);
                    let uvs_ok = shaped(
                        Semantic::TexCoords(0),
                        Dimensions::Vec2,
                        &[DataType::F32, DataType::U8, DataType::U16],
                    );
                    let reader = primitive.reader(|b| buffers.get(b.index()).map(|d| &d.0[..]));
                    let Some(positions) = reader.read_positions() else {
                        continue;
                    };
                    let positions: Vec<V3> =
                        positions.map(|p| transform_point(&world, p)).collect();
                    // Attributes must cover every vertex; a short one is dropped.
                    let normals: Option<Vec<V3>> = normals_ok
                        .then(|| reader.read_normals())
                        .flatten()
                        .map(|n| n.map(|n| transform_normal(&world, n)).collect::<Vec<_>>())
                        .filter(|n| n.len() >= positions.len());
                    let uvs: Option<Vec<[f32; 2]>> = uvs_ok
                        .then(|| reader.read_tex_coords(0))
                        .flatten()
                        .map(|t| t.into_f32().collect::<Vec<_>>())
                        .filter(|t| t.len() >= positions.len());
                    let indices: Vec<usize> = match reader.read_indices() {
                        Some(indices) => indices.into_u32().map(|i| i as usize).collect(),
                        None => (0..positions.len()).collect(),
                    };
                    let material = primitive.material().index().unwrap_or(default_material);
                    for tri in indices.chunks_exact(3) {
                        if tri.iter().any(|&i| i >= positions.len()) {
                            continue;
                        }
                        if model.triangles.len() >= MAX_TRIANGLES {
                            return Err(format!("the model has over {MAX_TRIANGLES} triangles"));
                        }
                        let pick = |list: &[V3]| [list[tri[0]], list[tri[1]], list[tri[2]]];
                        let p = pick(&positions);
                        for v in &p {
                            for (axis, value) in v.iter().enumerate() {
                                model.bounds.0[axis] = model.bounds.0[axis].min(*value);
                                model.bounds.1[axis] = model.bounds.1[axis].max(*value);
                            }
                        }
                        model.triangles.push(Triangle {
                            positions: p,
                            normals: normals.as_deref().map(pick),
                            uvs: uvs.as_ref().map(|uv| [uv[tri[0]], uv[tri[1]], uv[tri[2]]]),
                            material,
                        });
                    }
                }
            }
            for child in node.children() {
                if stack.len() >= MAX_NODE_VISITS {
                    return Err("the model's node tree is too large (or loops)".into());
                }
                stack.push((child, world));
            }
        }
        if model.triangles.is_empty() {
            return Err("the model has no triangle meshes".into());
        }
        Ok(model)
    }
}

/// An `Arc`'d model for the scene's cache.
pub(crate) fn parse_shared(bytes: &[u8]) -> Result<Arc<Model>, String> {
    Model::parse(bytes).map(Arc::new)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A binary glTF of `json` over `bin`.
    fn glb(json: &str, bin: &[u8]) -> Vec<u8> {
        let mut json = json.as_bytes().to_vec();
        while !json.len().is_multiple_of(4) {
            json.push(b' ');
        }
        let total = 12 + 8 + json.len() + 8 + bin.len();
        let mut glb = Vec::with_capacity(total);
        glb.extend_from_slice(b"glTF");
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&(total as u32).to_le_bytes());
        glb.extend_from_slice(&(json.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"JSON");
        glb.extend_from_slice(&json);
        glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"BIN\0");
        glb.extend_from_slice(bin);
        glb
    }

    #[test]
    fn looping_node_trees_are_refused_not_walked_forever() {
        for children in ["[0]", "[0,0,0,0]"] {
            let json = format!(
                r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],"nodes":[{{"children":{children}}}]}}"#
            );
            let error = Model::parse(&glb(&json, &[])).unwrap_err();
            assert!(error.contains("loops"), "{error}");
        }
    }

    #[test]
    fn garbage_is_an_error_not_a_panic() {
        assert!(Model::parse(b"not a model").is_err());
        assert!(Model::parse(b"glTF\x02\0\0\0\x0c\0\0\0").is_err());
    }
}
