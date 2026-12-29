//! OCW patch (spec 11.4.2, Upload pacing). Write the common tile layouts
//! one vertex at a time. Walking the mapped staging buffer once per
//! attribute turns a large upload into several passes of strided writes.

use super::Mesh;
use wgpu::WriteOnly;

/// The allocator passes exactly `mesh.get_vertex_buffer_size()` bytes.
/// That already accounts for the shortest attribute of an uneven mesh.
pub(super) fn write(mesh: &Mesh, output: WriteOnly<'_, [u8]>) {
    if cfg!(target_arch = "wasm32") || output.len() < 4096 {
        return mesh.write_packed_vertex_buffer_data(output);
    }
    let mut widths = [0; 5];
    let mut columns = [&[][..]; 5];
    for (i, (attribute, values)) in mesh.attributes().enumerate() {
        // A caller can replace the enum via Mesh::attribute_mut after
        // insertion. Let Bevy handle a column with a stale format.
        if i == columns.len() || wgpu::VertexFormat::from(values) != attribute.format {
            return mesh.write_packed_vertex_buffer_data(output);
        }
        widths[i] = attribute.format.size() as usize;
        columns[i] = values.get_bytes();
    }
    // Attributes are already in buffer order. Only their byte widths
    // matter, so this also handles other meshes with matching layouts.
    match widths {
        [12, 8, 8, 0, 0] => rows::<28, 0, 0>(output, columns),
        [12, 8, 8, 8, 0] => rows::<36, 8, 0>(output, columns),
        [12, 8, 8, 4, 8] => rows::<40, 4, 8>(output, columns),
        [12, 8, 8, 8, 8] => rows::<44, 8, 8>(output, columns),
        [12, 8, 8, 4, 16] => rows::<48, 4, 16>(output, columns),
        [12, 8, 8, 8, 16] => rows::<52, 8, 16>(output, columns),
        _ => mesh.write_packed_vertex_buffer_data(output),
    }
}

// Fixed widths let the compiler inline the copies. Use the same write-only
// interface as Bevy, without a second heap buffer or alignment assumptions.
fn rows<const SIZE: usize, const D: usize, const E: usize>(
    output: WriteOnly<'_, [u8]>,
    [a, b, c, d, e]: [&[u8]; 5],
) {
    const { assert!(SIZE == 28 + D + E) };
    let (vertices, remainder) = output.into_chunks::<SIZE>();
    debug_assert!(remainder.is_empty());
    for (i, dst) in vertices.into_iter().enumerate() {
        let mut row = [0; SIZE];
        row[..12].copy_from_slice(&a[i * 12..][..12]);
        row[12..20].copy_from_slice(&b[i * 8..][..8]);
        row[20..28].copy_from_slice(&c[i * 8..][..8]);
        row[28..28 + D].copy_from_slice(&d[i * D..][..D]);
        row[28 + D..].copy_from_slice(&e[i * E..][..E]);
        dst.write(row);
    }
}
