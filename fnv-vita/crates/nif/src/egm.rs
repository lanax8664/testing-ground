//! FaceGen EGM geometry-morph reader for `FREGM002` files.
//!
//! The published FaceGen SDK format is little-endian: an 8-byte magic, vertex
//! count, symmetric mode count, asymmetric mode count, Geometry Basis Version,
//! 40 reserved bytes, then all symmetric modes followed by all asymmetric
//! modes. Each mode is one `f32` scale followed by `vertex_count` triples of
//! signed `i16` deltas. A decoded delta is `scale * i16_delta`.
//!
//! FaceGen's SDK describes these modes as one-standard-deviation vertex
//! displacements and reconstructs a shape by linearly combining the modes.
//! `apply` therefore adds `coefficient * scale * delta` in file order: all
//! symmetric modes first, then all asymmetric modes. The coefficients passed
//! to `apply` must already be decoded into FaceGen standard-deviation units.
//!
//! Note on the header: the project request called the fourth header word a
//! timestamp. The published FaceGen specification calls it the Geometry Basis
//! Version. This reader preserves it under that documented name; the following
//! 40 bytes are retained as ten raw `u32` words without assigning meanings.

const MAGIC: &[u8; 8] = b"FREGM002";
const HEADER_BYTES: usize = 64;
const RESERVED_WORDS: usize = 10;
const SYMMETRIC_MODES: usize = 50;
const ASYMMETRIC_MODES: usize = 30;

#[derive(Debug, Clone)]
struct MorphMode {
    scale: f32,
    deltas: Vec<[i16; 3]>,
}

/// A parsed FaceGen geometry statistical-shape model.
#[derive(Debug, Clone)]
pub struct Egm {
    vertex_count: usize,
    geometry_basis_version: u32,
    reserved_header_words: [u32; RESERVED_WORDS],
    symmetric: Vec<MorphMode>,
    asymmetric: Vec<MorphMode>,
}

impl Egm {
    /// Parse a complete `FREGM002` file.
    ///
    /// The Fallout/FaceGen basis used by this driver has exactly 50 symmetric
    /// and 30 asymmetric modes. Truncated files, unexpected mode counts, and
    /// trailing bytes are rejected instead of being silently ignored.
    pub fn parse(bytes: &[u8]) -> Result<Egm, &'static str> {
        if bytes.len() < HEADER_BYTES {
            return Err("truncated EGM header");
        }
        if bytes.get(..8) != Some(&MAGIC[..]) {
            return Err("bad EGM magic");
        }

        let mut cursor = 8usize;
        let vertex_count = read_u32(bytes, &mut cursor)? as usize;
        let symmetric_count = read_u32(bytes, &mut cursor)? as usize;
        let asymmetric_count = read_u32(bytes, &mut cursor)? as usize;
        let geometry_basis_version = read_u32(bytes, &mut cursor)?;

        if symmetric_count != SYMMETRIC_MODES {
            return Err("unexpected EGM symmetric mode count");
        }
        if asymmetric_count != ASYMMETRIC_MODES {
            return Err("unexpected EGM asymmetric mode count");
        }

        let mut reserved_header_words = [0u32; RESERVED_WORDS];
        for word in &mut reserved_header_words {
            *word = read_u32(bytes, &mut cursor)?;
        }
        if cursor != HEADER_BYTES {
            return Err("invalid EGM header size");
        }

        // Validate the entire payload size before allocating any mode vectors.
        let bytes_per_mode = vertex_count
            .checked_mul(6)
            .and_then(|n| n.checked_add(4))
            .ok_or("EGM payload length overflow")?;
        let mode_count = symmetric_count
            .checked_add(asymmetric_count)
            .ok_or("EGM mode count overflow")?;
        let payload_bytes = mode_count
            .checked_mul(bytes_per_mode)
            .ok_or("EGM payload length overflow")?;
        let expected_bytes = HEADER_BYTES
            .checked_add(payload_bytes)
            .ok_or("EGM file length overflow")?;
        if bytes.len() < expected_bytes {
            return Err("truncated EGM morph data");
        }
        if bytes.len() > expected_bytes {
            return Err("unexpected trailing bytes in EGM file");
        }

        let mut symmetric = Vec::with_capacity(symmetric_count);
        for _ in 0..symmetric_count {
            symmetric.push(read_mode(bytes, &mut cursor, vertex_count)?);
        }
        let mut asymmetric = Vec::with_capacity(asymmetric_count);
        for _ in 0..asymmetric_count {
            asymmetric.push(read_mode(bytes, &mut cursor, vertex_count)?);
        }
        if cursor != bytes.len() {
            return Err("EGM payload size mismatch");
        }

        Ok(Egm {
            vertex_count,
            geometry_basis_version,
            reserved_header_words,
            symmetric,
            asymmetric,
        })
    }

    /// Number of vertices represented by this EGM.
    pub const fn vertex_count(&self) -> usize {
        self.vertex_count
    }

    /// Geometry Basis Version stored in the EGM header.
    pub const fn geometry_basis_version(&self) -> u32 {
        self.geometry_basis_version
    }

    /// The ten reserved header words, preserved exactly as little-endian u32s.
    pub const fn reserved_header_words(&self) -> &[u32; RESERVED_WORDS] {
        &self.reserved_header_words
    }

    pub fn symmetric_mode_count(&self) -> usize {
        self.symmetric.len()
    }

    pub fn asymmetric_mode_count(&self) -> usize {
        self.asymmetric.len()
    }

    /// Apply the symmetric and asymmetric FaceGen coefficients in place.
    ///
    /// `positions` must contain exactly `vertex_count()` entries. A length
    /// mismatch is a no-op, avoiding a partially morphed mesh. This function
    /// performs no allocation.
    pub fn apply(
        &self,
        positions: &mut [[f32; 3]],
        fggs: &[f32; SYMMETRIC_MODES],
        fgga: &[f32; ASYMMETRIC_MODES],
    ) {
        if positions.len() != self.vertex_count {
            return;
        }

        apply_modes(positions, &self.symmetric, fggs);
        apply_modes(positions, &self.asymmetric, fgga);
    }
}

impl Egm {
    /// c-364: the shape's vertices are the EGM's first ones, in order (vanilla headhuman: NIF 1,211 = TRI vertices,
    /// EGM 1,449 = those + 238 statistical vertices; NVForever actors.md §4 [observed]). Applies when the EGM
    /// covers the shape (positions.len() <= vertex_count); a shape larger than the EGM is left alone.
    pub fn apply_prefix(&self, positions: &mut [[f32; 3]], fggs: &[f32; SYMMETRIC_MODES], fgga: &[f32; ASYMMETRIC_MODES]) {
        if positions.len() > self.vertex_count { return; }
        apply_modes(positions, &self.symmetric, fggs);
        apply_modes(positions, &self.asymmetric, fgga);
    }
}

fn apply_modes<const N: usize>(
    positions: &mut [[f32; 3]],
    modes: &[MorphMode],
    coefficients: &[f32; N],
) {
    for (mode, &coefficient) in modes.iter().zip(coefficients.iter()) {
        let factor = coefficient * mode.scale;
        for (position, delta) in positions.iter_mut().zip(mode.deltas.iter()) {
            position[0] += factor * f32::from(delta[0]);
            position[1] += factor * f32::from(delta[1]);
            position[2] += factor * f32::from(delta[2]);
        }
    }
}

fn read_mode(
    bytes: &[u8],
    cursor: &mut usize,
    vertex_count: usize,
) -> Result<MorphMode, &'static str> {
    let scale = f32::from_bits(read_u32(bytes, cursor)?);
    let mut deltas = Vec::with_capacity(vertex_count);
    for _ in 0..vertex_count {
        deltas.push([
            read_i16(bytes, cursor)?,
            read_i16(bytes, cursor)?,
            read_i16(bytes, cursor)?,
        ]);
    }
    Ok(MorphMode { scale, deltas })
}

fn take<'a>(
    bytes: &'a [u8],
    cursor: &mut usize,
    count: usize,
) -> Result<&'a [u8], &'static str> {
    let end = (*cursor).checked_add(count).ok_or("EGM offset overflow")?;
    let value = bytes.get(*cursor..end).ok_or("truncated EGM file")?;
    *cursor = end;
    Ok(value)
}

fn read_u32(bytes: &[u8], cursor: &mut usize) -> Result<u32, &'static str> {
    let value = take(bytes, cursor, 4)?;
    Ok(u32::from_le_bytes([value[0], value[1], value[2], value[3]]))
}

fn read_i16(bytes: &[u8], cursor: &mut usize) -> Result<i16, &'static str> {
    let value = take(bytes, cursor, 2)?;
    Ok(i16::from_le_bytes([value[0], value[1]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_u32(bytes: &mut Vec<u8>, value: u32) {
        bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn push_i16(bytes: &mut Vec<u8>, value: i16) {
        bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn push_mode(bytes: &mut Vec<u8>, scale: f32, deltas: &[[i16; 3]]) {
        bytes.extend_from_slice(&scale.to_le_bytes());
        for delta in deltas {
            push_i16(bytes, delta[0]);
            push_i16(bytes, delta[1]);
            push_i16(bytes, delta[2]);
        }
    }

    fn two_vertex_egm() -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(MAGIC);
        push_u32(&mut bytes, 2); // vertices
        push_u32(&mut bytes, SYMMETRIC_MODES as u32);
        push_u32(&mut bytes, ASYMMETRIC_MODES as u32);
        push_u32(&mut bytes, 0x1234_5678); // Geometry Basis Version
        for value in 0..RESERVED_WORDS {
            push_u32(&mut bytes, 0xA0B0_C000 + value as u32);
        }

        push_mode(&mut bytes, 0.5, &[[2, 0, -2], [-2, 4, 0]]);
        for _ in 1..SYMMETRIC_MODES {
            push_mode(&mut bytes, 0.0, &[[0, 0, 0], [0, 0, 0]]);
        }
        push_mode(&mut bytes, 2.0, &[[1, 1, 1], [0, -1, 2]]);
        for _ in 1..ASYMMETRIC_MODES {
            push_mode(&mut bytes, 0.0, &[[0, 0, 0], [0, 0, 0]]);
        }
        bytes
    }

    #[test]
    fn parses_header_modes_and_applies_symmetric_then_asymmetric_deltas() {
        let bytes = two_vertex_egm();
        let egm = Egm::parse(&bytes).unwrap();
        assert_eq!(egm.vertex_count(), 2);
        assert_eq!(egm.geometry_basis_version(), 0x1234_5678);
        assert_eq!(egm.symmetric_mode_count(), 50);
        assert_eq!(egm.asymmetric_mode_count(), 30);
        assert_eq!(egm.reserved_header_words()[0], 0xA0B0_C000);
        assert_eq!(egm.reserved_header_words()[9], 0xA0B0_C009);

        let mut positions = [[10.0, 20.0, 30.0], [4.0, 5.0, 6.0]];
        let mut symmetric = [0.0; SYMMETRIC_MODES];
        let mut asymmetric = [0.0; ASYMMETRIC_MODES];
        symmetric[0] = 1.0;
        asymmetric[0] = 0.5;
        egm.apply(&mut positions, &symmetric, &asymmetric);
        assert_eq!(positions, [[12.0, 21.0, 30.0], [3.0, 6.0, 8.0]]);
    }

    #[test]
    fn rejects_bad_magic_truncation_wrong_counts_and_trailing_bytes() {
        let bytes = two_vertex_egm();
        assert!(matches!(Egm::parse(&[b"NOTANEGM".as_slice(), &[0u8; 64]].concat()), Err("bad EGM magic")));
        assert!(matches!(
            Egm::parse(&bytes[..bytes.len() - 1]),
            Err("truncated EGM morph data")
        ));

        let mut wrong_count = bytes.clone();
        wrong_count[16..20].copy_from_slice(&29u32.to_le_bytes());
        assert!(matches!(
            Egm::parse(&wrong_count),
            Err("unexpected EGM asymmetric mode count")
        ));

        let mut trailing = bytes;
        trailing.push(0);
        assert!(matches!(
            Egm::parse(&trailing),
            Err("unexpected trailing bytes in EGM file")
        ));
    }

    #[test]
    fn prefix_applies_to_the_first_vertices_only_when_covered() {
        let egm = Egm::parse(&two_vertex_egm()).unwrap();
        let mut symmetric = [0.0; SYMMETRIC_MODES];
        symmetric[0] = 1.0;
        let mut full = [[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]];
        egm.apply(&mut full, &symmetric, &[0.0; ASYMMETRIC_MODES]);
        let mut one = [[1.0, 2.0, 3.0]];
        egm.apply_prefix(&mut one, &symmetric, &[0.0; ASYMMETRIC_MODES]);
        assert_eq!(one[0], full[0]);
        let mut three = [[0.0; 3]; 3];
        egm.apply_prefix(&mut three, &symmetric, &[0.0; ASYMMETRIC_MODES]);
        assert_eq!(three, [[0.0; 3]; 3]);
    }

    #[test]
    fn vertex_count_mismatch_does_not_partially_apply_morphs() {
        let egm = Egm::parse(&two_vertex_egm()).unwrap();
        let mut positions = [[1.0, 2.0, 3.0]];
        let mut symmetric = [0.0; SYMMETRIC_MODES];
        symmetric[0] = 1.0;
        egm.apply(&mut positions, &symmetric, &[0.0; ASYMMETRIC_MODES]);
        assert_eq!(positions, [[1.0, 2.0, 3.0]]);
    }
}
