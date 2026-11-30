//! Reader and conservative fallback geometry for Bethesda SpeedTree `.spt` files.
//!
//! # Research answers (2026-11-30)
//!
//! ## 1. File structure and tag meanings
//!
//! **Verified on a third-party vanilla corpus audit, not an official IDV
//! specification:** the 20-byte prefix is `u32le(1000)`, `u32le(12)`, then
//! the 12-byte ASCII identifier `__IdvSpt_02_`. The body is a little-endian
//! tag stream whose payload size is tag-specific. A 159-file audit covering
//! FNV, FO3 and Oblivion walked all 159 files exactly to EOF using a
//! corpus-derived payload-shape table. No tag at or above 71000 occurred,
//! and no baked branch/frond/leaf vertex or index buffers were found. The
//! inspected files are procedural descriptions: texture paths, scalar and
//! vector parameters, BezierSpline text, section markers and packed records.
//! This is corpus-scoped; future or modded files may differ.
//!
//! Payload shapes that can be relied on include: length-prefixed strings
//! (`2000`, `4003`, `6000..=6007`, `6017`, `13005`, `14002`, `18005`,
//! `20002`); one-byte values; four-byte words; three-float vectors; fixed
//! opaque records (`8003`, `8005`, `8009` are 52 bytes); and count-prefixed
//! 32-byte arrays (`10002..=10004`). `6000..=6007`, `6017` and `13005` are
//! curve-text records. `1006` is the leaf-map count and `1014` the level
//! count. Tag `10002` is the leaf-region table: its 32-byte rows map leaf
//! maps into the TREE record's `ICON` atlas. Tags `10003` and `10004` have
//! the same row shape, but their roles are not established. Tags `4003` and
//! `14002` carry path-like strings commonly described as leaf/frond texture
//! paths; that naming is still corpus inference. Tag `2000` carries an
//! artist-side texture path in the supplied sample and should not be assumed
//! to be the runtime texture path: the game-facing foliage texture is TREE
//! `ICON`. Tag `13008` is a four-byte word, but its proposed frond-count
//! label was withdrawn because the value did not vary enough to verify it.
//! Tag `2005` sometimes matches TREE/REFR seed data, but does not replace
//! TREE `SNAM`. Most other semantic meanings remain open.
//!
//! Sources: the ByroRedux corpus notes and generated census
//! (<https://github.com/matiaszanolli/ByroRedux/blob/main/crates/spt/docs/format-notes.md>,
//! <https://github.com/matiaszanolli/ByroRedux/blob/main/crates/spt/docs/tag-census.md>);
//! independent legacy SPT converter / format notes
//! (<https://github.com/anahuj/spttools>). These are reverse-engineering
//! sources, not IDV-published specifications.
//!
//! ## 2. TREE fields and original runtime generation
//!
//! **Verified record layout:** fopdoc defines FNV and FO3 `TREE.SNAM` as
//! `uint32[]` SpeedTree seeds; `CNAM` as eight ordered values (leaf
//! curvature, minimum/maximum leaf angle, branch/leaf dimming, signed
//! shadow radius, rock speed and rustle speed); `BNAM` as `f32` width and
//! height; `ICON` as the large icon/texture filename; and `OBND` as the
//! object-bounds subrecord. These are ESM TREE fields, not `.spt` bytes.
//!
//! **Verified for classic SpeedTreeRT API, not specifically Bethesda's exact
//! runtime build:** a publicly mirrored IDV `SpeedTreeRT.h` (release 1.6.0,
//! 2003) exposes `LoadTree` and `Compute(seed)`, and its geometry result
//! includes indexed branch and frond buffers, leaf geometry, and simple /
//! 360-degree / horizontal billboards. It also exposes wind and LOD
//! computation. This supports the general model that the engine computes
//! branch, frond and leaf geometry and billboard representations from the
//! procedural tree data. It does **not** establish the exact FNV SpeedTreeRT
//! version, Gamebryo integration, generation equations, seed usage, wind
//! behavior or LOD thresholds. No authoritative public IDV SpeedTreeRT 4.x
//! or Bethesda-specific runtime specification was located; the mirrored
//! header is an older classic API reference, not proof of FNV's exact build.
//!
//! Sources: fopdoc FNV / FO3 TREE schemas
//! (<https://tes5edit.github.io/fopdoc/FalloutNV/Records/TREE.html>,
//! <https://tes5edit.github.io/fopdoc/Fallout3/Records/TREE.html>); public
//! SpeedTreeRT header mirror
//! (<https://github.com/multiversemmo/MultiversePlatform/blob/master/lib/SpeedTree/include/SpeedTreeRT.h>).
//!
//! ## 3. Reproduction without proprietary SpeedTreeRT
//!
//! **Reproducible now:** read texture paths, scalar/vector payloads, curves,
//! level markers, leaf-map counts, and the 32-byte leaf-atlas regions. This
//! is enough to start a clean-room leaf-card renderer, but exact card
//! placement and branch/frond generation require reconstructing undocumented
//! generator rules and validating against game output. There are no baked
//! branch meshes to decode in the inspected corpus.
//!
//! **Important fallback limitation:** `TREE.ICON` is observed as a leaf
//! texture atlas, with tag `10002` selecting leaf regions; it is not shown
//! to be a complete tree silhouette. FNV's GECK reference says distant tree
//! rendering uses Object LOD billboards. Therefore this module's two-crossed
//! quad helper is only a placeholder that samples the full supplied texture;
//! it is not a faithful reconstruction of SpeedTree's billboard or FNV
//! Object LOD. Exact billboard pivot, texture source, orientation and LOD
//! switching remain unverified here. `OBND` must be read from the TREE record.
//!
//! Source: GECK Wiki, World Spaces / Tree and Object LOD
//! (<https://geckwiki.com/index.php/World_Spaces>); ByroRedux leaf-region
//! observations in `format-notes.md` above.
//!
//! **Next steps:** (1) run this reader over every extracted FNV `.spt` and
//! confirm exact EOF, tag offsets and payload shapes; (2) parse TREE `OBND`,
//! `ICON`, `SNAM`, `CNAM` and `BNAM` alongside the SPT resource; (3) use
//! `10002` plus leaf-map parameters to prototype atlas-backed leaf cards;
//! (4) compare geometry against in-game captures before naming more tags or
//! implementing branch/frond generation; (5) use the game's Object LOD
//! billboard assets for distant trees rather than treating `ICON` as a full
//! tree impostor.

use std::fmt;
use std::str;

/// The fixed prefix tag used by inspected Bethesda `.spt` files.
pub const SPT_HEADER_TAG: u32 = 1000;
/// Identifier stored in the length-prefixed header string.
pub const SPT_IDENTIFIER: &[u8] = b"__IdvSpt_02_";
/// Header size for the known identifier (tag + length + 12 identifier bytes).
pub const SPT_HEADER_SIZE: usize = 20;

/// Safety cap for any length-prefixed string or array body.
pub const MAX_COUNTED_PAYLOAD_BYTES: usize = 64 * 1024;

/// Errors produced while reading a SpeedTree file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SptError {
    /// Fewer bytes remained than the requested field needed.
    Truncated {
        offset: usize,
        needed: usize,
        remaining: usize,
    },
    /// The first tag was not the known version-string tag 1000.
    InvalidHeaderTag(u32),
    /// Header tag 1000 did not contain the known identifier.
    UnsupportedIdentifier(Vec<u8>),
    /// A length/count computation overflowed the addressable size.
    LengthOverflow { offset: usize },
    /// A counted payload exceeded the conservative allocation bound.
    PayloadTooLarge { offset: usize, requested: usize, maximum: usize },
}

impl fmt::Display for SptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated { offset, needed, remaining } => write!(
                f,
                "truncated .spt at {offset:#x}: need {needed} bytes, have {remaining}"
            ),
            Self::InvalidHeaderTag(tag) => {
                write!(f, "invalid .spt header tag {tag} (expected {SPT_HEADER_TAG})")
            }
            Self::UnsupportedIdentifier(bytes) => write!(
                f,
                "unsupported .spt identifier {:?}",
                String::from_utf8_lossy(bytes)
            ),
            Self::LengthOverflow { offset } => {
                write!(f, ".spt payload length overflow at {offset:#x}")
            }
            Self::PayloadTooLarge { offset, requested, maximum } => write!(
                f, ".spt counted payload at {offset:#x} is {requested} bytes (limit {maximum})"
            ),
        }
    }
}

impl std::error::Error for SptError {}

/// Payload shape inferred for a known tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SptTagKind {
    /// No payload; the next four bytes begin the next tag.
    Bare,
    /// One-byte payload.
    U8,
    /// Four-byte payload, retained as raw little-endian bits.
    U32,
    /// Three consecutive little-endian `f32` values.
    Vec3,
    /// Fixed-size opaque payload.
    Fixed(u8),
    /// `u32` byte length followed by that many bytes.
    String,
    /// `u32` element count followed by `count * stride` bytes.
    ArrayBytes { stride: u8 },
    /// Tag not in the current dictionary. Its remaining file tail is opaque.
    Unknown,
}

/// One tag and its exact bytes after the four-byte tag word.
///
/// For `String` and `ArrayBytes`, `payload` includes the four-byte length/count
/// prefix. For `Unknown`, `payload` contains every remaining byte in the file,
/// because the unknown tag's own payload boundary cannot be inferred safely.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SptTag {
    pub tag: u32,
    pub kind: SptTagKind,
    /// Offset of the tag word in the original file.
    pub offset: usize,
    /// Wire payload bytes, excluding the tag word.
    pub payload: Vec<u8>,
}

impl SptTag {
    /// Number of payload bytes represented by this entry.
    pub fn payload_len(&self) -> usize {
        self.payload.len()
    }

    /// Total number of bytes this entry consumed, including its tag word.
    /// For an unknown tag this is the opaque tail length plus the tag word.
    pub fn wire_len(&self) -> usize {
        4usize.saturating_add(self.payload.len())
    }

    /// Decode a `U8` payload.
    pub fn as_u8(&self) -> Option<u8> {
        if self.kind == SptTagKind::U8 {
            self.payload.first().copied()
        } else {
            None
        }
    }

    /// Decode a `U32` payload without interpreting its numeric meaning.
    pub fn as_u32(&self) -> Option<u32> {
        if self.kind != SptTagKind::U32 || self.payload.len() != 4 {
            return None;
        }
        Some(u32::from_le_bytes([
            self.payload[0],
            self.payload[1],
            self.payload[2],
            self.payload[3],
        ]))
    }

    /// Reinterpret a `U32` payload as an IEEE-754 `f32` when appropriate.
    pub fn as_f32(&self) -> Option<f32> {
        self.as_u32().map(f32::from_bits)
    }

    /// Decode a three-float payload.
    pub fn as_vec3(&self) -> Option<[f32; 3]> {
        if self.kind != SptTagKind::Vec3 || self.payload.len() != 12 {
            return None;
        }
        Some([
            f32::from_bits(u32::from_le_bytes([
                self.payload[0], self.payload[1], self.payload[2], self.payload[3],
            ])),
            f32::from_bits(u32::from_le_bytes([
                self.payload[4], self.payload[5], self.payload[6], self.payload[7],
            ])),
            f32::from_bits(u32::from_le_bytes([
                self.payload[8], self.payload[9], self.payload[10], self.payload[11],
            ])),
        ])
    }

    /// Borrow the contents of a length-prefixed string as bytes.
    ///
    /// Bytes are not forced to UTF-8; use `as_str` when text is needed.
    pub fn string_bytes(&self) -> Option<&[u8]> {
        if self.kind != SptTagKind::String || self.payload.len() < 4 {
            return None;
        }
        Some(&self.payload[4..])
    }

    /// Borrow the contents of a length-prefixed string as UTF-8 text.
    pub fn as_str(&self) -> Option<&str> {
        str::from_utf8(self.string_bytes()?).ok()
    }

    /// Element count for a count-prefixed array.
    pub fn array_count(&self) -> Option<u32> {
        if !matches!(self.kind, SptTagKind::ArrayBytes { .. }) || self.payload.len() < 4 {
            return None;
        }
        Some(u32::from_le_bytes([
            self.payload[0], self.payload[1], self.payload[2], self.payload[3],
        ]))
    }

    /// Borrow the packed array bytes, excluding the four-byte count prefix.
    pub fn array_bytes(&self) -> Option<&[u8]> {
        if !matches!(self.kind, SptTagKind::ArrayBytes { .. }) || self.payload.len() < 4 {
            return None;
        }
        Some(&self.payload[4..])
    }
}

/// Parsed header. The identifier bytes are retained exactly as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SptHeader {
    pub marker_tag: u32,
    pub identifier: Vec<u8>,
    /// Offset of the first body tag (20 for the known Bethesda identifier).
    pub body_offset: usize,
}

impl SptHeader {
    pub fn identifier_str(&self) -> Option<&str> {
        str::from_utf8(&self.identifier).ok()
    }
}

/// A parsed `.spt` procedural definition.
///
/// TREE-record `OBND`, `ICON`, `SNAM`, `CNAM` and `BNAM` are not embedded in
/// this resource; the ESM reader must supply those separately to the renderer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SptTree {
    pub header: SptHeader,
    /// Tags in original stream order. Unknown tags terminate structured
    /// parsing and preserve the remainder of the file in their `payload`.
    pub tags: Vec<SptTag>,
}

impl SptTree {
    /// Parse a Bethesda `__IdvSpt_02_` file.
    pub fn parse(bytes: &[u8]) -> Result<Self, SptError> {
        parse_spt(bytes)
    }

    /// Find the first tag with this id.
    pub fn tag(&self, id: u32) -> Option<&SptTag> {
        self.tags.iter().find(|entry| entry.tag == id)
    }

    /// Iterate over entries with this tag id.
    pub fn tags_with_id(&self, id: u32) -> impl Iterator<Item = &SptTag> {
        self.tags.iter().filter(move |entry| entry.tag == id)
    }

    /// Number of leaf maps (tag 1006, corpus-verified role).
    pub fn leaf_map_count(&self) -> Option<u32> {
        self.tag(1006).and_then(SptTag::as_u32)
    }

    /// Number of procedural levels (tag 1014, corpus-verified role).
    pub fn level_count(&self) -> Option<u32> {
        self.tag(1014).and_then(SptTag::as_u32)
    }

    /// Raw four-byte word at tag 13008. Its semantic role is unverified.
    pub fn tag_13008_word(&self) -> Option<u32> {
        self.tag(13008).and_then(SptTag::as_u32)
    }

    /// The tag-2005 value, which the corpus audit found matching TREE/REFR
    /// seed data in many (not all) records. It is not the complete SNAM list.
    pub fn seed_candidate(&self) -> Option<u32> {
        self.tag(2005).and_then(SptTag::as_u32)
    }

    /// Path-like strings from tag 2000. In the supplied sample this is an
    /// artist-side bark texture path; do not assume it is runtime-resolved.
    pub fn tag_2000_path_candidates(&self) -> impl Iterator<Item = &str> {
        self.tags_with_id(2000).filter_map(SptTag::as_str)
    }

    /// Path-like strings from tag 4003, commonly associated with leaf maps.
    /// Treat the leaf-texture semantic label as provisional.
    pub fn tag_4003_path_candidates(&self) -> impl Iterator<Item = &str> {
        self.tags_with_id(4003).filter_map(SptTag::as_str)
    }

    /// Path-like strings from tag 14002, commonly associated with frond maps.
    /// Treat the frond-texture semantic label as provisional.
    pub fn tag_14002_path_candidates(&self) -> impl Iterator<Item = &str> {
        self.tags_with_id(14002).filter_map(SptTag::as_str)
    }

    /// The three known 52-byte opaque blocks. Their semantic names and
    /// internal field layouts have not been established.
    pub fn opaque_52_byte_blocks(&self) -> impl Iterator<Item = &SptTag> {
        self.tags.iter().filter(|entry| matches!(entry.tag, 8003 | 8005 | 8009))
    }

    /// `BezierSpline` text blobs in their original stream order. The exact
    /// semantics of the curve header numbers remain unverified.
    pub fn curve_texts(&self) -> impl Iterator<Item = (u32, &str)> {
        self.tags.iter().filter_map(|entry| {
            let is_curve = matches!(entry.tag, 6000..=6007 | 6017 | 13005);
            if is_curve {
                entry.as_str().map(|text| (entry.tag, text))
            } else {
                None
            }
        })
    }

    /// Leaf-atlas region records (tag 10002), each 32 bytes.
    /// The internal eight-word layout is retained raw, not interpreted.
    pub fn leaf_region_arrays(&self) -> impl Iterator<Item = &SptTag> {
        self.tags_with_id(10002)
    }

    /// The other two count-prefixed 32-byte arrays. Their exact roles are
    /// not verified; entries are preserved raw.
    pub fn other_32_byte_arrays(&self) -> impl Iterator<Item = &SptTag> {
        self.tags.iter().filter(|entry| matches!(entry.tag, 10003 | 10004))
    }

    /// All three count-prefixed 32-byte arrays, in stream order.
    pub fn arrays_32_byte_rows(&self) -> impl Iterator<Item = &SptTag> {
        self.tags.iter().filter(|entry| matches!(entry.tag, 10002..=10004))
    }

    /// First unknown tag, if present. Its payload is the opaque file tail.
    pub fn unknown_tail(&self) -> Option<&SptTag> {
        self.tags.iter().find(|entry| entry.kind == SptTagKind::Unknown)
    }
}

/// Parse a Bethesda `__IdvSpt_02_` file.
pub fn parse_spt(bytes: &[u8]) -> Result<SptTree, SptError> {
    let marker_tag = read_u32(bytes, 0)?;
    if marker_tag != SPT_HEADER_TAG {
        return Err(SptError::InvalidHeaderTag(marker_tag));
    }

    let identifier_len = read_u32(bytes, 4)? as usize;
    if identifier_len > MAX_COUNTED_PAYLOAD_BYTES {
        return Err(SptError::PayloadTooLarge {
            offset: 4,
            requested: identifier_len,
            maximum: MAX_COUNTED_PAYLOAD_BYTES,
        });
    }
    let identifier_end = 8usize
        .checked_add(identifier_len)
        .ok_or(SptError::LengthOverflow { offset: 4 })?;
    require_range(bytes, 8, identifier_len)?;
    let identifier = bytes[8..identifier_end].to_vec();
    if identifier.as_slice() != SPT_IDENTIFIER {
        return Err(SptError::UnsupportedIdentifier(identifier));
    }

    let header = SptHeader {
        marker_tag,
        identifier,
        body_offset: identifier_end,
    };
    let mut cursor = identifier_end;
    let mut tags = Vec::new();

    while cursor < bytes.len() {
        let remaining = bytes.len() - cursor;
        if remaining < 4 {
            return Err(SptError::Truncated {
                offset: cursor,
                needed: 4,
                remaining,
            });
        }

        let tag_offset = cursor;
        let tag = read_u32(bytes, cursor)?;
        cursor += 4;
        let kind = tag_kind(tag);

        if kind == SptTagKind::Unknown {
            // Unknown tag payload size is not encoded uniformly. Keeping all
            // bytes after the tag is the only lossless, bounds-safe choice.
            tags.push(SptTag {
                tag,
                kind,
                offset: tag_offset,
                payload: bytes[cursor..].to_vec(),
            });
            break;
        }

        let payload_len = payload_length(bytes, cursor, kind)?;
        require_range(bytes, cursor, payload_len)?;
        let end = cursor
            .checked_add(payload_len)
            .ok_or(SptError::LengthOverflow { offset: cursor })?;
        tags.push(SptTag {
            tag,
            kind,
            offset: tag_offset,
            payload: bytes[cursor..end].to_vec(),
        });
        cursor = end;
    }

    Ok(SptTree { header, tags })
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, SptError> {
    require_range(bytes, offset, 4)?;
    Ok(u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ]))
}

fn require_range(bytes: &[u8], offset: usize, needed: usize) -> Result<(), SptError> {
    let remaining = bytes.len().saturating_sub(offset);
    if offset > bytes.len() || needed > remaining {
        return Err(SptError::Truncated {
            offset,
            needed,
            remaining,
        });
    }
    Ok(())
}

fn payload_length(
    bytes: &[u8],
    offset: usize,
    kind: SptTagKind,
) -> Result<usize, SptError> {
    match kind {
        SptTagKind::Bare => Ok(0),
        SptTagKind::U8 => Ok(1),
        SptTagKind::U32 => Ok(4),
        SptTagKind::Vec3 => Ok(12),
        SptTagKind::Fixed(len) => Ok(len as usize),
        SptTagKind::String => {
            let len = read_u32(bytes, offset)? as usize;
            if len > MAX_COUNTED_PAYLOAD_BYTES {
                return Err(SptError::PayloadTooLarge {
                    offset,
                    requested: len,
                    maximum: MAX_COUNTED_PAYLOAD_BYTES,
                });
            }
            4usize
                .checked_add(len)
                .ok_or(SptError::LengthOverflow { offset })
        }
        SptTagKind::ArrayBytes { stride } => {
            let count = read_u32(bytes, offset)? as usize;
            let body = count
                .checked_mul(stride as usize)
                .ok_or(SptError::LengthOverflow { offset })?;
            if body > MAX_COUNTED_PAYLOAD_BYTES {
                return Err(SptError::PayloadTooLarge {
                    offset,
                    requested: body,
                    maximum: MAX_COUNTED_PAYLOAD_BYTES,
                });
            }
            4usize
                .checked_add(body)
                .ok_or(SptError::LengthOverflow { offset })
        }
        SptTagKind::Unknown => Ok(bytes.len().saturating_sub(offset)),
    }
}

/// Return the corpus-derived payload shape for a known vanilla tag.
///
/// This is deliberately a shape dictionary, not a claim that every tag's
/// semantic name or numeric interpretation is known.
pub fn tag_kind(tag: u32) -> SptTagKind {
    use SptTagKind::*;

    match tag {
        // Header string; normally consumed separately by `parse_spt`.
        1000 | 2000 | 4003 | 6000..=6007 | 6017 | 13005 | 14002 | 18005 | 20002 => String,

        // Bare section / block markers.
        1001..=1005
        | 1007..=1012
        | 1015..=1017
        | 8000
        | 8001
        | 9000
        | 9001
        | 9005
        | 9006
        | 10000
        | 10001
        | 11000
        | 11001
        | 12000
        | 12001
        | 13000
        | 13001
        | 5644
        | 14000
        | 14001
        | 15000
        | 15001
        | 16000
        | 16001
        | 18000
        | 18001
        | 19000
        | 19001
        | 20000
        | 20001 => Bare,

        // One-byte flags / booleans.
        2002 | 3003 | 3006 | 3009 | 4000 | 5006 | 6015 | 6016 | 13007 | 15002
        | 20003 | 20004 | 22000 => U8,

        // Four-byte words (some are integers, some are floats; retain bits).
        1006
        | 1014
        | 2001
        | 2003
        | 2005..=2007
        | 3000..=3002
        | 3004
        | 3005
        | 3007
        | 3008
        | 3010
        | 4002
        | 4007
        | 5005
        | 6008..=6014
        | 8002
        | 8004
        | 8006..=8008
        | 9002..=9004
        | 9007..=9014
        | 11002
        | 13002..=13004
        | 13006
        | 13008..=13013
        | 14003..=14008
        | 15003
        | 16002..=16014
        | 19002
        | 21000
        | 21001 => U32,

        // Three-float vectors.
        4001 | 4004..=4006 | 5000..=5004 | 18002..=18004 => Vec3,

        // Fixed-size structures whose interiors are not decoded.
        8003 | 8005 | 8009 => Fixed(52),
        12002 => Fixed(16),
        12003 => Fixed(20),
        20005 => Fixed(32),

        // Count-prefixed arrays: count * 8 floats (32 bytes per row).
        10002..=10004 => ArrayBytes { stride: 32 },

        _ => Unknown,
    }
}

/// One vertex in the fallback tree billboard.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BillboardVertex {
    /// Local position. The helper uses +Z as the vertical axis.
    pub position: [f32; 3],
    /// Full-texture UV coordinate.
    pub uv: [f32; 2],
}

/// Two vertical quads crossing at right angles around the tree's local axis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BillboardQuad {
    /// Each quad is ordered bottom-left, bottom-right, top-right, top-left.
    pub quads: [[BillboardVertex; 4]; 2],
}

/// Build a low-cost crossed-billboard fallback from TREE `BNAM` dimensions.
///
/// The result is centered horizontally at the origin and rooted at `z = 0`.
/// Both quads use the entire texture rectangle. As TREE.ICON is observed to
/// be a leaf atlas, this full-sheet mapping is only a placeholder; it does not
/// create the distant Object LOD billboard or select an individual leaf-map
/// region. The caller must supply a texture and treat this convention as
/// provisional.
pub fn billboard_quad(bnam_w: f32, bnam_h: f32) -> BillboardQuad {
    let half_w = bnam_w * 0.5;
    let bottom_left_uv = [0.0, 1.0];
    let bottom_right_uv = [1.0, 1.0];
    let top_right_uv = [1.0, 0.0];
    let top_left_uv = [0.0, 0.0];

    let xz = [
        BillboardVertex { position: [-half_w, 0.0, 0.0], uv: bottom_left_uv },
        BillboardVertex { position: [half_w, 0.0, 0.0], uv: bottom_right_uv },
        BillboardVertex { position: [half_w, 0.0, bnam_h], uv: top_right_uv },
        BillboardVertex { position: [-half_w, 0.0, bnam_h], uv: top_left_uv },
    ];
    let yz = [
        BillboardVertex { position: [0.0, -half_w, 0.0], uv: bottom_left_uv },
        BillboardVertex { position: [0.0, half_w, 0.0], uv: bottom_right_uv },
        BillboardVertex { position: [0.0, half_w, bnam_h], uv: top_right_uv },
        BillboardVertex { position: [0.0, -half_w, bnam_h], uv: top_left_uv },
    ];

    BillboardQuad { quads: [xz, yz] }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_u32(out: &mut Vec<u8>, value: u32) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn push_tag(out: &mut Vec<u8>, tag: u32) {
        push_u32(out, tag);
    }

    fn push_string(out: &mut Vec<u8>, text: &[u8]) {
        push_u32(out, text.len() as u32);
        out.extend_from_slice(text);
    }

    fn synthetic_dump_prefix() -> Vec<u8> {
        let mut bytes = Vec::new();
        // Same 20-byte header as the supplied WastelandShrub01 dump.
        push_tag(&mut bytes, 1000);
        push_string(&mut bytes, SPT_IDENTIFIER);

        // The first body records have the same ordering and payload shapes as
        // offsets 0x14 onward in the supplied hex dump.
        push_tag(&mut bytes, 1002); // bare marker
        push_tag(&mut bytes, 2000);
        push_string(
            &mut bytes,
            b"C:\\Noah\\Fallout\\Trees\\WastelandShrub01\\\\WastelandShrub01Bark.tga",
        );
        push_tag(&mut bytes, 2001);
        bytes.extend_from_slice(&[0x22, 0x80, 0x89, 0x44]);
        push_tag(&mut bytes, 2002);
        bytes.push(0x00);
        push_tag(&mut bytes, 2003);
        bytes.extend_from_slice(&[0x27, 0x00, 0xC8, 0x42]);
        push_tag(&mut bytes, 2005);
        bytes.extend_from_slice(&[0x9D, 0x9E, 0x02, 0x00]);
        push_tag(&mut bytes, 2006);
        bytes.extend_from_slice(&[0x00, 0x00, 0x48, 0x42]);
        push_tag(&mut bytes, 2007);
        bytes.extend_from_slice(&[0x00, 0x00, 0x20, 0x41]);
        push_tag(&mut bytes, 1014);
        push_u32(&mut bytes, 4);
        push_tag(&mut bytes, 1016);
        push_tag(&mut bytes, 6000);
        push_string(
            &mut bytes,
            b"BezierSpline 0\t1\t50\n{\n\n\t2\n\t0 0 0.707107 0.707107 0.079604\n\t1 0.519875 0.999636 -0.0269686 0.871068\n\n}\n",
        );
        push_tag(&mut bytes, 6001);
        push_string(
            &mut bytes,
            b"BezierSpline 0\t0\t0\n{\n\n\t2\n\t0 1 0.714831 -0.699297 0.079604\n\t1 0.000782381 0.699609 -0.714526 0.107006\n\n}\n",
        );

        // Add leaf/frond texture names and counts to exercise the other
        // independently observed texture-path and count families.
        push_tag(&mut bytes, 1006);
        push_u32(&mut bytes, 1);
        push_tag(&mut bytes, 4003);
        push_string(&mut bytes, b"WastelandShrub01Foliage.dds");
        push_tag(&mut bytes, 10002);
        push_u32(&mut bytes, 1);
        bytes.extend_from_slice(&[0x5A; 32]);
        push_tag(&mut bytes, 13008);
        push_u32(&mut bytes, 1);
        push_tag(&mut bytes, 14002);
        push_string(&mut bytes, b"WastelandShrub01Frond.dds");
        bytes
    }

    #[test]
    fn parses_supplied_dump_layout_prefix() {
        let bytes = synthetic_dump_prefix();
        let tree = parse_spt(&bytes).expect("synthetic .spt prefix parses");

        assert_eq!(tree.header.marker_tag, 1000);
        assert_eq!(tree.header.identifier_str(), Some("__IdvSpt_02_"));
        assert_eq!(tree.header.body_offset, SPT_HEADER_SIZE);
        assert_eq!(tree.tags[0].tag, 1002);
        assert_eq!(tree.tags[0].kind, SptTagKind::Bare);
        assert_eq!(tree.tags[0].payload_len(), 0);
        assert_eq!(tree.tag(2002).and_then(SptTag::as_u8), Some(0));

        assert_eq!(tree.tag_2000_path_candidates().next(), Some(
            "C:\\Noah\\Fallout\\Trees\\WastelandShrub01\\\\WastelandShrub01Bark.tga"
        ));
        assert_eq!(tree.tag_4003_path_candidates().next(), Some("WastelandShrub01Foliage.dds"));
        assert_eq!(tree.tag_14002_path_candidates().next(), Some("WastelandShrub01Frond.dds"));
        assert_eq!(tree.leaf_map_count(), Some(1));
        assert_eq!(tree.level_count(), Some(4));
        assert_eq!(tree.curve_texts().take(2).count(), 2);
        let leaf_region = tree.leaf_region_arrays().next().expect("leaf region array");
        assert_eq!(leaf_region.array_count(), Some(1));
        assert_eq!(leaf_region.array_bytes(), Some(&[0x5A; 32][..]));
        assert_eq!(tree.tag_13008_word(), Some(1));
        assert_eq!(tree.seed_candidate(), Some(0x0002_9E9D));

        let far = tree.tag(2001).and_then(SptTag::as_f32).expect("tag 2001 float bits");
        assert!((far - f32::from_bits(0x4489_8022)).abs() < f32::EPSILON);
    }

    #[test]
    fn preserves_unknown_tag_and_entire_opaque_tail() {
        let mut bytes = Vec::new();
        push_tag(&mut bytes, 1000);
        push_string(&mut bytes, SPT_IDENTIFIER);
        push_tag(&mut bytes, 1002);
        push_tag(&mut bytes, 0xDEAD_BEEF);
        bytes.extend_from_slice(&[0x10, 0x20, 0x30, 0x40, 0x50]);

        let tree = parse_spt(&bytes).expect("unknown tag is preserved, not fatal");
        let unknown = tree.unknown_tail().expect("unknown tail exists");
        assert_eq!(unknown.tag, 0xDEAD_BEEF);
        assert_eq!(unknown.kind, SptTagKind::Unknown);
        assert_eq!(unknown.payload.as_slice(), &[0x10, 0x20, 0x30, 0x40, 0x50]);
    }

    #[test]
    fn bounds_checks_string_and_array_lengths() {
        let mut truncated_string = Vec::new();
        push_tag(&mut truncated_string, 1000);
        push_string(&mut truncated_string, SPT_IDENTIFIER);
        push_tag(&mut truncated_string, 2000);
        push_u32(&mut truncated_string, 20);
        truncated_string.extend_from_slice(b"short");
        assert!(matches!(parse_spt(&truncated_string), Err(SptError::Truncated { .. })));

        let mut truncated_array = Vec::new();
        push_tag(&mut truncated_array, 1000);
        push_string(&mut truncated_array, SPT_IDENTIFIER);
        push_tag(&mut truncated_array, 10002);
        push_u32(&mut truncated_array, 2);
        truncated_array.extend_from_slice(&[0; 32]);
        assert!(matches!(parse_spt(&truncated_array), Err(SptError::Truncated { .. })));
    }

    #[test]
    fn rejects_counted_payload_over_safety_cap() {
        let mut bytes = Vec::new();
        push_tag(&mut bytes, 1000);
        push_string(&mut bytes, SPT_IDENTIFIER);
        push_tag(&mut bytes, 2000);
        push_u32(&mut bytes, (MAX_COUNTED_PAYLOAD_BYTES + 1) as u32);
        assert!(matches!(
            parse_spt(&bytes),
            Err(SptError::PayloadTooLarge { requested, .. })
                if requested == MAX_COUNTED_PAYLOAD_BYTES + 1
        ));
    }

    #[test]
    fn rejects_wrong_header_and_truncated_tag_word() {
        let mut wrong = Vec::new();
        push_tag(&mut wrong, 999);
        assert!(matches!(parse_spt(&wrong), Err(SptError::InvalidHeaderTag(999))));

        let mut short_body = Vec::new();
        push_tag(&mut short_body, 1000);
        push_string(&mut short_body, SPT_IDENTIFIER);
        short_body.extend_from_slice(&[0xAA, 0xBB]);
        assert!(matches!(parse_spt(&short_body), Err(SptError::Truncated { .. })));
    }

    #[test]
    fn parses_optional_empty_sections_curves_markers_and_all_array_tables() {
        let mut bytes = Vec::new();
        push_tag(&mut bytes, 1000);
        push_string(&mut bytes, SPT_IDENTIFIER);

        // Optional path can be present but empty.
        push_tag(&mut bytes, 18005);
        push_string(&mut bytes, b"");

        // Corpus-observed block marker: it must not terminate parsing.
        push_tag(&mut bytes, 5644);
        push_tag(&mut bytes, 1014);
        push_u32(&mut bytes, 0);

        // Curve-text payload and empty/non-empty 32-byte tables.
        push_tag(&mut bytes, 13005);
        push_string(&mut bytes, b"BezierSpline 0\n{\n}\n");
        push_tag(&mut bytes, 10002);
        push_u32(&mut bytes, 0);
        push_tag(&mut bytes, 10003);
        push_u32(&mut bytes, 1);
        bytes.extend_from_slice(&[0x33; 32]);
        push_tag(&mut bytes, 10004);
        push_u32(&mut bytes, 0);

        // Fixed opaque row and marker/value pair found in the tag census.
        push_tag(&mut bytes, 4004);
        bytes.extend_from_slice(&1.0f32.to_le_bytes());
        bytes.extend_from_slice(&2.0f32.to_le_bytes());
        bytes.extend_from_slice(&3.0f32.to_le_bytes());
        push_tag(&mut bytes, 8003);
        bytes.extend_from_slice(&[0x55; 52]);
        push_tag(&mut bytes, 20005);
        bytes.extend_from_slice(&[0x44; 32]);
        push_tag(&mut bytes, 13001);
        push_tag(&mut bytes, 15000);

        let tree = parse_spt(&bytes).expect("mixed optional sections parse");
        assert_eq!(tree.level_count(), Some(0));
        assert_eq!(tree.tag_2000_path_candidates().count(), 0);
        assert_eq!(tree.curve_texts().next(), Some((13005, "BezierSpline 0\n{\n}\n")));
        assert_eq!(tree.leaf_region_arrays().next().and_then(SptTag::array_count), Some(0));
        assert_eq!(tree.other_32_byte_arrays().count(), 2);
        assert_eq!(tree.arrays_32_byte_rows().count(), 3);
        assert_eq!(tree.opaque_52_byte_blocks().count(), 1);
        assert_eq!(tree.tag(4004).and_then(SptTag::as_vec3), Some([1.0, 2.0, 3.0]));
        assert_eq!(tree.tag(20005).map(SptTag::payload_len), Some(32));
        assert_eq!(tree.tag(5644).map(SptTag::payload_len), Some(0));
        assert_eq!(tree.tags.last().map(|tag| tag.tag), Some(15000));
    }

    #[test]
    fn accepts_header_only_file() {
        let mut bytes = Vec::new();
        push_tag(&mut bytes, 1000);
        push_string(&mut bytes, SPT_IDENTIFIER);
        let tree = parse_spt(&bytes).expect("header-only file parses");
        assert_eq!(tree.header.body_offset, SPT_HEADER_SIZE);
        assert!(tree.tags.is_empty());
    }

    #[test]
    fn accepts_zero_length_optional_string() {
        let mut bytes = Vec::new();
        push_tag(&mut bytes, 1000);
        push_string(&mut bytes, SPT_IDENTIFIER);
        push_tag(&mut bytes, 2000);
        push_string(&mut bytes, b"");
        let tree = parse_spt(&bytes).expect("empty path is a valid counted string");
        assert_eq!(tree.tag_2000_path_candidates().next(), Some(""));
    }

    #[test]
    fn billboard_is_two_crossed_vertical_quads_with_full_uvs() {
        let billboard = billboard_quad(175.0, 175.0);
        assert_eq!(billboard.quads.len(), 2);
        assert_eq!(billboard.quads[0][0].position, [-87.5, 0.0, 0.0]);
        assert_eq!(billboard.quads[0][2].position, [87.5, 0.0, 175.0]);
        assert_eq!(billboard.quads[1][0].position, [0.0, -87.5, 0.0]);
        assert_eq!(billboard.quads[1][2].position, [0.0, 87.5, 175.0]);
        assert_eq!(billboard.quads[0][0].uv, [0.0, 1.0]);
        assert_eq!(billboard.quads[0][2].uv, [1.0, 0.0]);
        assert_eq!(billboard.quads[1][0].uv, [0.0, 1.0]);
        assert_eq!(billboard.quads[1][2].uv, [1.0, 0.0]);
    }
}

