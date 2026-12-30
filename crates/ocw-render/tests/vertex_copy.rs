//! The renderer is a patched dependency outside the main workspace.
//! Exercise its actual upload function in the normal desktop test suite.

use bevy::mesh::{
    Mesh, MeshVertexAttribute, PrimitiveTopology, VertexAttributeValues, VertexFormat,
};
use wgpu::WriteOnly;

#[path = "../../../vendor/bevy_render/src/mesh/vertex_copy.rs"]
mod vertex_copy;

fn compare(widths: &[usize], count: usize, shorten: Option<usize>) {
    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, Default::default());
    for (i, &width) in widths.iter().enumerate().rev() {
        let n = count - usize::from(shorten == Some(i));
        let value = |j: usize| (i * 100000 + j) as u32;
        let data = match width {
            4 => VertexAttributeValues::Uint32((0..n).map(value).collect()),
            8 => VertexAttributeValues::Uint32x2((0..n).map(|j| [value(j), 1]).collect()),
            12 => VertexAttributeValues::Uint32x3((0..n).map(|j| [value(j), 2, 3]).collect()),
            16 => VertexAttributeValues::Uint32x4((0..n).map(|j| [value(j), 4, 5, 6]).collect()),
            _ => unreachable!(),
        };
        let attr = MeshVertexAttribute::new("Test", i as u64, VertexFormat::from(&data));
        mesh.insert_attribute(attr, data);
    }
    let expected = mesh.create_packed_vertex_buffer_data();
    // An unaligned subslice catches assumptions about the staging buffer.
    let mut actual = vec![0xA5; expected.len() + 2];
    vertex_copy::write(&mesh, WriteOnly::from_mut(&mut actual[1..=expected.len()]));
    assert_eq!(actual[0], 0xA5);
    assert_eq!(*actual.last().unwrap(), 0xA5);
    assert_eq!(&actual[1..=expected.len()], expected);
}

#[test]
fn tile_layouts_match_bevy_including_uneven_attributes() {
    for widths in [
        &[12, 8, 8][..],
        &[12, 8, 8, 8],
        &[12, 8, 8, 4, 8],
        &[12, 8, 8, 8, 8],
        &[12, 8, 8, 4, 16],
        &[12, 8, 8, 8, 16],
    ] {
        compare(widths, 257, None);
        for i in 0..widths.len() {
            compare(widths, 257, Some(i));
        }
    }
}

#[test]
fn fallback_matches_bevy_for_small_and_other_meshes() {
    compare(&[12, 8, 8], 0, None);
    compare(&[12, 8, 8], 2, None);
    compare(&[12, 12], 257, None);
    compare(&[12, 8, 8, 4, 16, 8], 257, None);
}

#[test]
fn fallback_preserves_bevy_writes_when_a_column_changes_format() {
    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, Default::default());
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[1.0; 3]; 257]);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, vec![[2.0; 2]; 257]);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, vec![[3.0; 2]; 257]);
    *mesh.attribute_mut(Mesh::ATTRIBUTE_UV_1).unwrap() =
        VertexAttributeValues::Uint32(vec![4; 257]);

    let mut expected = vec![0xA5; mesh.get_vertex_buffer_size()];
    let mut actual = expected.clone();
    mesh.write_packed_vertex_buffer_data(WriteOnly::from_mut(&mut expected[..]));
    vertex_copy::write(&mesh, WriteOnly::from_mut(&mut actual[..]));
    assert_eq!(actual, expected);
}
